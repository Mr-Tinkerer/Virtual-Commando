// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Saves everything that was in the memory of the app when it crashed
//! (planning/07-logging.md, section 6.1). It can have passwords and pictures
//! of VM screens, so this only runs when the user chose it for this report.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gettextrs::gettext;
use gtk::prelude::*;
use gtk::{gio, glib};
use virtual_commando_core::job::{self, JobContext, JobHandle, JobSpec};
use virtual_commando_core::{ErrorDetail, ErrorKind, VcError};
use virtual_commando_libvirt::crash_report::{Coredumpctl, Crash};

use crate::format;

/// How often to say how much there is so far.
const TELL_EVERY: Duration = Duration::from_millis(250);

/// Starts to save it next to `report`. It is compressed, because it often has
/// several hundred megabytes, and most of them are empty.
pub fn save(tool: Coredumpctl, crash: Crash, report: PathBuf) -> JobHandle {
    let spec = JobSpec {
        title: gettext("Saving the memory dump"),
        done: gettext("The memory dump is next to the report"),
        can_cancel: true,
    };
    job::spawn(spec, move |job| {
        let (path, file) = create(&report)?;
        let result = write(job, &tool, &crash, &path, &file);
        match &result {
            Ok(size) => tracing::info!(path = %path.display(), size, "memory dump saved"),
            // A part of it is of no use, but as private as the whole.
            Err(_) => {
                if let Err(error) = fs::remove_file(&path) {
                    tracing::warn!(path = %path.display(), "part of a dump is left: {error}");
                }
            }
        }
        result.map(|_| ())
    })
}

/// Never replaces a file, because nobody was asked about that.
fn create(report: &Path) -> Result<(PathBuf, gio::FileOutputStream), VcError> {
    let name = report.file_stem().unwrap_or_default().to_string_lossy();
    let mut number = 1;
    loop {
        let name = match number {
            1 => format!("{name}.core.gz"),
            _ => format!("{name}-{number}.core.gz"),
        };
        let path = report.with_file_name(name);
        // Only the user can read it, from the start.
        let flags = gio::FileCreateFlags::PRIVATE;
        match gio::File::for_path(&path).create(flags, gio::Cancellable::NONE) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.matches(gio::IOErrorEnum::Exists) => number += 1,
            Err(error) => return Err(not_saved(&error)),
        }
    }
}

/// Returns how much was in memory.
fn write(
    job: &JobContext,
    tool: &Coredumpctl,
    crash: &Crash,
    path: &Path,
    file: &gio::FileOutputStream,
) -> Result<u64, VcError> {
    // A USB stick, for example, can have a file system without permissions.
    let is_private = fs::metadata(path).is_ok_and(|file| file.permissions().mode() & 0o077 == 0);
    if !is_private {
        return Err(VcError::new(
            ErrorKind::Failed,
            gettext(
                "Other users could read the memory dump in this folder. Save the report in another one, such as your home folder.",
            ),
        ));
    }
    let compressor = gio::ZlibCompressor::new(gio::ZlibCompressorFormat::Gzip, -1);
    let output = gio::ConverterOutputStream::new(file, &compressor);
    let mut size = 0;
    let mut told = Instant::now();
    let result = tool.read_dump(crash, job.cancel_token(), |chunk| {
        let (_, error) = output
            .write_all(chunk, gio::Cancellable::NONE)
            .map_err(|error| not_saved(&error))?;
        if let Some(error) = error {
            return Err(not_saved(&error));
        }
        size += chunk.len() as u64;
        if told.elapsed() >= TELL_EVERY {
            told = Instant::now();
            // Translators: {} is a size such as 120 MB.
            job.status(gettext("{} read so far").replace("{}", &format::bytes(size)));
        }
        Ok(())
    });
    // The end is only written now. After an error, there is nothing to save.
    let closed = output.close(gio::Cancellable::NONE);
    result?;
    closed.map_err(|error| not_saved(&error))?;
    Ok(size)
}

fn not_saved(error: &glib::Error) -> VcError {
    let text = if error.matches(gio::IOErrorEnum::NoSpace) {
        gettext("There is not enough free space for the memory dump.")
    } else {
        gettext("The memory dump could not be saved in this folder.")
    };
    VcError::new(ErrorKind::Failed, text).with_detail(ErrorDetail {
        message: error.to_string(),
        source: "file".into(),
        code: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use virtual_commando_core::Time;
    use virtual_commando_core::job::JobUpdate;
    use virtual_commando_libvirt::crash_report::Search;

    use super::*;

    /// What each process number does is in the script.
    fn start(pid: u32, report: &Path) -> JobHandle {
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../vc-libvirt/tests/coredumpctl.sh"
        );
        let tool = Coredumpctl::new(script, Duration::from_secs(30));
        let start = Time::parse("2026-12-24T10:00:00.000Z").unwrap();
        match tool.find(pid, start, None) {
            Search::Found(crash) => save(tool, crash, report.into()),
            other => panic!("{other:?}"),
        }
    }

    fn result(job: &JobHandle) -> Result<(), VcError> {
        loop {
            if let JobUpdate::Finished(result) = job.updates().recv_blocking().unwrap() {
                return result;
            }
        }
    }

    struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            let name = format!("vc-dump-{name}-{}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn names(&self) -> Vec<String> {
            let files = fs::read_dir(&self.0).unwrap();
            let name = |file: std::io::Result<fs::DirEntry>| file.unwrap().file_name();
            let mut names: Vec<_> = files
                .map(|file| name(file).into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_dump_is_private_and_compressed() {
        let folder = TestFolder::new("whole");
        let report = folder.0.join("report.txt");
        for _ in 0..2 {
            result(&start(4242, &report)).unwrap();
        }
        // The second one does not replace the first.
        assert_eq!(folder.names(), ["report-2.core.gz", "report.core.gz"]);
        let path = folder.0.join("report.core.gz");
        let file = fs::metadata(&path).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
        assert!(file.len() < 100_000);
        let unpacked = std::process::Command::new("gzip")
            .args(["-dc".as_ref(), path.as_os_str()])
            .output()
            .unwrap();
        assert_eq!(unpacked.stdout.len(), 1_000_008);
        assert!(unpacked.stdout.ends_with(b"the end\n"));
    }

    #[test]
    fn nothing_is_left_of_half_a_dump() {
        let folder = TestFolder::new("half");
        let report = folder.0.join("report.txt");
        assert!(result(&start(4006, &report)).is_err());
        assert_eq!(folder.names(), [""; 0]);

        let job = start(4004, &report);
        while folder.names().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        job.cancel();
        assert_eq!(result(&job).unwrap_err().kind(), ErrorKind::Cancelled);
        assert_eq!(folder.names(), [""; 0]);

        let error = result(&start(4242, &folder.0.join("gone/report.txt"))).unwrap_err();
        assert!(error.summary().contains("could not be saved"));
    }
}
