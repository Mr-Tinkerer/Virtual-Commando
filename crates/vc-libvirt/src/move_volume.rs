// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Moves a volume to another storage pool. Like for a new name, the app moves
//! the file itself, because a copy by libvirt loses the snapshots in it. Then
//! every VM and image that needs the file gets its new path. If one of them
//! can't, everything goes back.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use gettextrs::gettext;
use virt::connect::Connect;
use virt::sys;
use virtual_commando_core::job::{JobContext, JobHandle, JobSpec, JobStep};
use virtual_commando_core::{BoxFuture, ErrorKind, VcError, VmId};
use virtual_commando_xml::{DomainDef, PoolDef, PoolType, VolumeDef, VolumeType};

use crate::call::Call;
use crate::connection::{LibvirtConnection, OwnChange};
use crate::delete::{Users, has_host_files, source_path, with_volume};
use crate::domain::{definition, has_managed_save, lookup as lookup_vm};
use crate::error::from_virt;
use crate::object_error::pool as virt_pool;
use crate::rename::{Move, Mover, refresh_pools, remember, snapshots, use_paths};
use crate::storage::{lookup, lookup_volume, read_volume, refresh};
use crate::usage::{Usage, VolumeRole, all_paths};

/// How often the app looks how much of a file is copied.
const PROGRESS: Duration = Duration::from_millis(500);

struct Plan {
    /// The first one is the volume. The others are based on it.
    moves: Vec<Move>,
    /// Every way that a VM writes the old path, with the new one.
    paths: HashMap<String, String>,
    vms: Vec<VmId>,
    /// The names of the pools.
    old_pool: String,
    new_pool: String,
    /// The space that it takes up.
    size: u64,
}

fn refused(kind: ErrorKind, text: String) -> VcError {
    VcError::new(kind, text)
}

/// The folder of a pool that a file can be in.
fn folder(definition: &PoolDef) -> Option<&str> {
    let has_files = matches!(
        definition.kind(),
        Some(PoolType::Directory | PoolType::FileSystem | PoolType::NetworkFileSystem)
    );
    let path = definition.path().filter(|_| has_files)?;
    Some(path.trim_end_matches('/'))
}

/// Finds out who needs the volume, and fails if it can't move now.
fn plan(connect: &Connect, pool: &str, name: &str, target: &str) -> Result<Plan, VcError> {
    if !has_host_files(connect) {
        let text = gettext("The app can only move the files of this computer");
        return Err(refused(ErrorKind::Unsupported, text));
    }
    refresh_both(connect, pool, target);
    let old_pool = lookup(connect, pool)?;
    let volume = read_volume(&lookup_volume(connect, pool, name)?)?;
    let new_pool = lookup(connect, target)?;
    let new_pool_name = new_pool.name().map_err(virt_pool)?;
    let xml = new_pool.xml_desc(0).map_err(virt_pool)?;
    let new_definition =
        PoolDef::parse(xml).map_err(|error| VcError::internal(error.to_string()))?;
    let is_active = new_pool.is_active().map_err(virt_pool)?;
    let (Some(from), Some(folder)) = (
        volume.path().map(str::to_owned),
        folder(&new_definition).filter(|_| is_active),
    ) else {
        let text = gettext("Files can only move to a running storage pool with a folder");
        return Err(refused(ErrorKind::Unsupported, text));
    };
    let to = format!("{folder}/{name}");
    let is_there = |path: &str| std::fs::symlink_metadata(path).is_ok();
    if is_there(&to) || new_pool.lookup_storage_vol_by_name(name).is_ok() {
        let text = gettext("There is already a file with this name in “{pool}”");
        let text = text.replace("{pool}", &new_pool_name);
        return Err(refused(ErrorKind::Conflict, text));
    }

    let usage = Usage::read(connect)?;
    // libvirt or the TPM look for these in one place.
    let is_fixed = matches!(
        usage.role(&volume),
        VolumeRole::SavedState | VolumeRole::TpmState
    );
    let is_file = matches!(volume.kind(), None | Some(VolumeType::File));
    if is_fixed || !is_file || is_link(&from) {
        let text = gettext("This file only works where it is now");
        return Err(refused(ErrorKind::Unsupported, text));
    }
    let vms = usage.vms(&volume);
    for vm in &vms {
        check_off(connect, vm)?;
    }

    let mut paths = BTreeSet::from([from.clone()]);
    let place = usage.normal(&from);
    let is_it = |path: &str| usage.normal(path) == place;
    for vm in &vms {
        let domain = lookup_vm(connect, vm).map_err(|error| from_virt(&error))?;
        let stored = definition(&domain, sys::VIR_DOMAIN_XML_INACTIVE)?;
        let mut add = |definition: &DomainDef| {
            let mut found = Vec::new();
            all_paths(definition.element(), &mut found);
            paths.extend(found.into_iter().filter(|it| is_it(it)).map(str::to_owned));
            let disks = definition.disks().filter_map(|disk| disk.source());
            let disks = disks.filter_map(|source| source_path(connect, &source));
            paths.extend(disks.filter(|path| is_it(path)));
        };
        add(&stored);
        for (snapshot, _) in snapshots(&domain)? {
            let mut found = Vec::new();
            all_paths(snapshot.element(), &mut found);
            paths.extend(found.into_iter().filter(|it| is_it(it)).map(str::to_owned));
        }
    }

    // Looks everywhere, also in the pools that are not running.
    let mut users = Users::find(connect, &VmId::new(""))?;
    users.look_around(connect, &from)?;
    let mut moves = vec![Move {
        backing: own_backing(&volume)?,
        format: format_of(&volume),
        from: from.clone(),
        to: to.clone(),
        is_optional: false,
    }];
    for path in users.overlays(&from) {
        let xml = with_volume(connect, &path, |volume| volume.xml_desc(0))?;
        let Some(overlay) = xml.and_then(|xml| VolumeDef::parse(xml).ok()) else {
            continue;
        };
        let old = overlay.backing_path().unwrap_or(&from).to_owned();
        moves.push(Move {
            backing: Some((to.clone(), old, format_of(&volume))),
            format: format_of(&overlay),
            from: path.clone(),
            to: path,
            is_optional: false,
        });
    }

    let size = volume.allocation().unwrap_or(0);
    let free = new_definition.available();
    if !moves[0].is_rename() && free.is_some_and(|free| free < size) {
        let text = gettext("There is not enough space in “{pool}”");
        let text = text.replace("{pool}", &new_pool_name);
        return Err(refused(ErrorKind::Failed, text));
    }
    Ok(Plan {
        moves,
        paths: paths.into_iter().map(|path| (path, to.clone())).collect(),
        vms,
        old_pool: old_pool.name().map_err(virt_pool)?,
        new_pool: new_pool_name,
        size,
    })
}

fn is_link(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|file| file.is_symlink())
}

fn format_of(volume: &VolumeDef) -> String {
    let format = volume.format();
    format.map_or_else(|| "raw".into(), |format| format.as_str().to_owned())
}

/// The image can have a path in it that is relative to its folder. libvirt
/// always tells the whole one, so that is what it gets.
fn own_backing(volume: &VolumeDef) -> Result<Option<(String, String, String)>, VcError> {
    let Some(path) = volume.backing_path().filter(|path| path.starts_with('/')) else {
        return Ok(None);
    };
    let Some(format) = volume.backing_format() else {
        let text = gettext("Its backing file has no known format");
        return Err(refused(ErrorKind::Unsupported, text));
    };
    let format = format.as_str().to_owned();
    Ok(Some((path.to_owned(), path.to_owned(), format)))
}

/// Fails if a VM has the volume open, or will want it at the old place.
fn check_off(connect: &Connect, vm: &VmId) -> Result<(), VcError> {
    let virt = |error| from_virt(&error);
    let domain = lookup_vm(connect, vm).map_err(virt)?;
    let text = if domain.is_active().map_err(virt)? {
        gettext("“{vm}” uses it and is running. Shut it down first.")
    } else if has_managed_save(&domain).map_err(virt)? {
        gettext(
            "“{vm}” uses it and is suspended to disk. Start it and shut it down, or discard its saved state first.",
        )
    } else {
        return Ok(());
    };
    let stored = definition(&domain, sys::VIR_DOMAIN_XML_INACTIVE)?;
    let name = stored.title().or(stored.name()).unwrap_or_default();
    Err(refused(ErrorKind::InvalidState, text.replace("{vm}", name)))
}

fn run(
    connect: &Connect,
    pool: &str,
    name: &str,
    target: &str,
    own_change: impl Fn(&Connect, &VmId) -> OwnChange,
    job: &mut JobContext,
) -> Result<(), VcError> {
    let plan = plan(connect, pool, name, target)?;
    job.plan(vec![JobStep {
        title: name.into(),
        detail: plan.moves[0].to.clone(),
    }]);
    job.step(0);
    let mover = move_files(&plan, job)?;
    // Otherwise, the new paths look like changes by another program.
    let _own: Vec<_> = plan.vms.iter().map(|vm| own_change(connect, vm)).collect();
    let result = update_vms(connect, &plan).and_then(|done| {
        let kept = mover.keep();
        if kept.is_err() {
            go_back(connect, &plan, &done);
        }
        kept
    });
    refresh_both(connect, pool, target);
    refresh_pools(connect, &plan.moves);
    result
}

/// libvirt does not notice by itself that a file is somewhere else.
fn refresh_both(connect: &Connect, pool: &str, target: &str) {
    for pool in [pool, target] {
        let refreshed = lookup(connect, pool).and_then(|it| refresh(connect, &it));
        if let Err(error) = refreshed {
            tracing::warn!("Could not refresh a storage pool: {}", error.full_text());
        }
    }
}

/// Waits for the file. On another file system, that is a copy, which can take
/// long.
fn move_files(plan: &Plan, job: &mut JobContext) -> Result<Mover, VcError> {
    let file = &plan.moves[0];
    if file.is_rename() || plan.size == 0 {
        return Mover::start(&plan.moves);
    }
    thread::scope(|scope| {
        let (done, is_done) = mpsc::channel::<()>();
        scope.spawn(move || {
            while is_done.recv_timeout(PROGRESS) == Err(mpsc::RecvTimeoutError::Timeout) {
                let copied = std::fs::metadata(Path::new(&file.to)).map_or(0, |file| {
                    use std::os::unix::fs::MetadataExt;
                    file.blocks() * 512
                });
                job.progress((copied as f64 / plan.size as f64).min(1.0));
            }
        });
        let result = Mover::start(&plan.moves);
        drop(done);
        result
    })
}

/// Returns the VMs that it changed.
fn update_vms<'a>(connect: &Connect, plan: &'a Plan) -> Result<Vec<&'a VmId>, VcError> {
    let mut done = Vec::new();
    for vm in &plan.vms {
        // Moving the file may have waited for a password.
        let result = check_off(connect, vm)
            .and_then(|()| use_paths(connect, vm, plan.paths.clone(), Some(&plan.new_pool)));
        match result {
            Ok(files) => {
                remember(vm.to_string(), files);
                done.push(vm);
            }
            Err(error) => {
                go_back(connect, plan, &done);
                return Err(error);
            }
        }
    }
    Ok(done)
}

/// The file goes back too, so the VMs need the old path again.
fn go_back(connect: &Connect, plan: &Plan, vms: &[&VmId]) {
    let file = &plan.moves[0];
    let paths = HashMap::from([(file.to.clone(), file.from.clone())]);
    for vm in vms {
        match use_paths(connect, vm, paths.clone(), Some(&plan.old_pool)) {
            Ok(files) => remember(vm.to_string(), files),
            Err(error) => {
                tracing::warn!("Could not restore a definition: {}", error.full_text());
            }
        }
    }
}

impl LibvirtConnection {
    /// Fails if the volume can't move to the pool `target` now, and says why.
    pub fn check_move(
        &self,
        pool: &str,
        name: &str,
        target: &str,
    ) -> BoxFuture<'static, Result<(), VcError>> {
        let (pool, name, target) = (pool.to_owned(), name.to_owned(), target.to_owned());
        self.call(Call::read("check a move"), move |connect| {
            plan(connect, &pool, &name, &target).map(drop)
        })
    }

    /// Moves a volume to the pool `target`, and tells the VMs and images that
    /// use it. Only files of this computer, and only while no VM runs with it.
    pub fn move_volume(&self, pool: &str, name: &str, target: &str) -> JobHandle {
        let text = |text: String| text.replace("{name}", name);
        let spec = JobSpec {
            title: text(gettext("Moving {name}")),
            done: text(gettext("{name} was moved")),
            can_cancel: false,
        };
        let (pool, name, target) = (pool.to_owned(), name.to_owned(), target.to_owned());
        let own_change = self.own_changes();
        self.object_job(spec, move |connect, job| {
            run(connect, &pool, &name, &target, own_change, job)
        })
    }
}
