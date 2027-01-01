// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::{Cell, OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};
use virtual_commando_core::{Time, Usage};

use super::graph::{Data, Line, LineColor, round_up};
use super::graph_card::{Graph, VcGraphCard};
use crate::library::{Point, SPAN, StatsGuard, VcVm, watch};
use crate::logging::view::local_time;
use crate::{format, settings};

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/performance.ui")]
    pub struct VcPerformance {
        #[template_child]
        pub graphs: TemplateChild<gtk::Box>,
        #[template_child]
        pub cpu: TemplateChild<VcGraphCard>,
        #[template_child]
        pub memory: TemplateChild<VcGraphCard>,
        #[template_child]
        pub disks: TemplateChild<VcGraphCard>,
        #[template_child]
        pub network: TemplateChild<VcGraphCard>,
        #[template_child]
        pub last_run: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub stopped_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub duration_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub storage_row: TemplateChild<adw::ActionRow>,
        pub vm: OnceCell<VcVm>,
        pub guard: RefCell<Option<StatsGuard>>,
        /// Follows the window while this shows.
        pub window: RefCell<Option<(gtk::Window, glib::SignalHandlerId)>>,
        pub is_reading: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcPerformance {
        const NAME: &'static str = "VcPerformance";
        type Type = super::VcPerformance;
        type ParentType = gtk::Box;

        fn class_init(klass: &mut Self::Class) {
            VcGraphCard::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcPerformance {}
    impl WidgetImpl for VcPerformance {
        fn map(&self) {
            self.parent_map();
            let this = self.obj();
            let window = this.root().and_downcast::<gtk::Window>();
            let window = window.map(|window| {
                let handler = window.connect_suspended_notify(glib::clone!(
                    #[weak]
                    this,
                    move |_| this.measure()
                ));
                (window, handler)
            });
            self.window.replace(window);
            this.measure();
            this.read_storage();
        }

        fn unmap(&self) {
            self.parent_unmap();
            if let Some((window, handler)) = self.window.take() {
                window.disconnect(handler);
            }
            self.guard.take();
        }
    }
    impl BoxImpl for VcPerformance {}
}

glib::wrapper! {
    /// What a running VM does, or when one that is off was last on.
    pub struct VcPerformance(ObjectSubclass<imp::VcPerformance>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl VcPerformance {
    /// Called once, right after it was created.
    pub fn set_vm(&self, vm: &VcVm) {
        let _ = self.imp().vm.set(vm.clone());
        watch(vm, "stats-changed", self, Self::draw);
        watch(vm, "changed", self, Self::update);
        for key in ["stats-devices", "stats-guest-memory"] {
            watch(
                &settings::app(),
                &format!("changed::{key}"),
                self,
                Self::draw,
            );
        }
        self.update();
    }

    fn vm(&self) -> &VcVm {
        self.imp().vm.get().expect("set by set_vm()")
    }

    fn update(&self) {
        let imp = self.imp();
        let (is_active, run) = self.vm().with(|vm| (vm.state.is_active(), vm.last_run));
        let was_active = imp.graphs.is_visible();
        imp.graphs.set_visible(is_active);
        imp.last_run.set_visible(!is_active);
        self.measure();
        if is_active {
            self.draw();
            return;
        }
        let run = run.unwrap_or_default();
        let unknown = || gettext("Unknown");
        let stopped = run.stopped.map(time_text);
        imp.stopped_row
            .set_subtitle(&stopped.unwrap_or_else(unknown));
        let length = run.stopped.zip(run.started).map(|(to, from)| to.0 - from.0);
        let length = length.map(format::duration);
        imp.duration_row
            .set_subtitle(&length.unwrap_or_else(unknown));
        // Only what happened while the app was there is certain.
        let tip = gettext("The app only knows this if it was open at that time.");
        for (row, is_known) in [
            (&imp.stopped_row, run.stopped.is_some()),
            (
                &imp.duration_row,
                run.stopped.is_some() && run.started.is_some(),
            ),
        ] {
            row.set_tooltip_text((!is_known).then_some(tip.as_str()));
        }
        if was_active {
            self.read_storage();
        }
    }

    /// Only while the graphs are on the screen.
    fn measure(&self) {
        let imp = self.imp();
        let window = imp.window.borrow();
        let is_visible = window
            .as_ref()
            .is_some_and(|(window, _)| !window.is_suspended());
        if !(is_visible && imp.graphs.is_visible()) {
            imp.guard.take();
        } else if imp.guard.borrow().is_none()
            && let Some(connection) = self.vm().connection()
        {
            imp.guard.replace(Some(connection.watch_stats()));
        }
    }

    fn draw(&self) {
        let imp = self.imp();
        let vm = self.vm();
        let points = vm.history();
        let vcpus = vm.with(|vm| vm.vcpus).unwrap_or(1).max(1);
        imp.cpu.show(graph(
            &points,
            &[(LineColor::Blue, None)],
            |_, point| point.cpu.map(|cpu| (cpu / f64::from(vcpus)).min(1.0)),
            Some(1.0),
            format::percent,
            format::vcpus(vcpus),
        ));

        let last = points.iter().rev().find_map(|point| point.memory);
        let total = last.map(|memory| memory.usage.total);
        let total = total.or(vm.with(|vm| vm.memory)).unwrap_or(1);
        let is_of_host = last.is_some_and(|memory| !memory.is_from_guest);
        let mut note = gettext("of {total}").replace("{total}", &format::bytes(total));
        if is_of_host {
            note = format!("{note} · {}", gettext("on the host"));
        }
        let mut memory = graph(
            &points,
            &[(LineColor::Purple, None)],
            |_, point| point.memory.map(|memory| memory.usage.used as f64),
            Some(total as f64),
            |value| format::bytes(value as u64),
            note,
        );
        memory.note_tooltip = is_of_host.then(|| {
            gettext("The guest does not say how much it uses, so this is what the VM takes up on the host.")
        });
        imp.memory.show(memory);

        let has_devices = settings::app().boolean("stats-devices");
        imp.disks.set_visible(has_devices);
        imp.network.set_visible(has_devices);
        if !has_devices {
            return;
        }
        imp.disks.show(graph(
            &points,
            &[
                (LineColor::Green, Some(gettext("Read"))),
                (LineColor::Blue, Some(gettext("Write"))),
            ],
            |line, point| [point.disk_read, point.disk_written][line],
            None,
            format::speed,
            String::new(),
        ));
        imp.network.show(graph(
            &points,
            &[
                (LineColor::Orange, Some(gettext("In"))),
                (LineColor::Purple, Some(gettext("Out"))),
            ],
            |line, point| [point.received, point.sent][line],
            None,
            format::speed,
            String::new(),
        ));
    }

    fn read_storage(&self) {
        let imp = self.imp();
        let vm = self.vm();
        let connection = vm.connection();
        let Some(provider) = connection.and_then(|connection| connection.provider()) else {
            return;
        };
        if vm.with(|vm| vm.state.is_active()) || imp.is_reading.replace(true) {
            return;
        }
        let work = provider.disk_usage(&vm.id());
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                let result = work.await;
                let imp = this.imp();
                imp.is_reading.set(false);
                // The call logs it if it fails.
                let text = result.ok().flatten().map(storage_text);
                imp.storage_row.set_visible(text.is_some());
                imp.storage_row.set_subtitle(&text.unwrap_or_default());
            }
        ));
    }
}

fn storage_text(Usage { used, total }: Usage) -> String {
    format::usage(used, total)
}

/// Such as "Today, 14:05" or "24 Dec 2026, 14:05".
fn time_text(time: Time) -> String {
    let clock = local_time(time, "%H:%M");
    let day = |time| local_time(time, "%F");
    let now = Time::now();
    let date = if day(time) == day(now) {
        gettext("Today")
    } else if day(time) == day(Time(now.0 - 86_400_000)) {
        gettext("Yesterday")
    } else {
        local_time(time, "%-d %b %Y")
    };
    gettext("{date}, {time}")
        .replace("{date}", &date)
        .replace("{time}", &clock)
}

/// `value` gets the number of the line. Without `max`, the top follows the
/// values.
fn graph(
    points: &[Point],
    lines: &[(LineColor, Option<String>)],
    value: impl Fn(usize, &Point) -> Option<f64>,
    max: Option<f64>,
    format: fn(f64) -> String,
    note: String,
) -> Graph {
    let mut data = Data {
        span: SPAN.as_secs_f64(),
        lines: lines
            .iter()
            .map(|(color, _)| Line {
                color: *color,
                values: Vec::new(),
            })
            .collect(),
        ..Data::default()
    };
    let now = points.last().map(|point| point.time);
    for point in points {
        let age = now.map_or(0.0, |now| (now - point.time).as_secs_f64());
        if point.is_first && !data.ages.is_empty() {
            // Nobody measured before it, so the line has a gap.
            data.ages.push(age);
            data.lines
                .iter_mut()
                .for_each(|line| line.values.push(None));
        }
        data.ages.push(age);
        for (index, line) in data.lines.iter_mut().enumerate() {
            line.values.push(value(index, point));
        }
    }
    let highest = data.lines.iter().flat_map(|line| &line.values);
    let highest = highest.flatten().copied().fold(0.0, f64::max);
    data.max = max.unwrap_or_else(|| round_up(highest));
    let has_none = data.lines.iter().all(|line| {
        let mut values = line.values.iter();
        values.all(Option::is_none)
    });
    Graph {
        // The first one has no speed.
        is_unknown: has_none && points.iter().any(|point| !point.is_first),
        data,
        names: lines.iter().filter_map(|(_, name)| name.clone()).collect(),
        note,
        note_tooltip: None,
        format,
    }
}
