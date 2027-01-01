// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What a VM did in the last minute, made from the measurements of its host.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use virtual_commando_core::{MemoryUse, VmStats};

/// What the graphs show.
pub const SPAN: Duration = Duration::from_secs(60);

/// What a VM did up to a moment. Speeds are in bytes per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub time: Instant,
    /// Nothing was measured between this one and the one before.
    pub is_first: bool,
    /// Nanoseconds of processor time per nanosecond, so 2 are two busy vCPUs.
    pub cpu: Option<f64>,
    pub memory: Option<MemoryUse>,
    pub disk_read: Option<f64>,
    pub disk_written: Option<f64>,
    pub received: Option<f64>,
    pub sent: Option<f64>,
}

/// The newest points, oldest first.
#[derive(Default)]
pub struct History {
    points: VecDeque<Point>,
    /// The last measurement, if the next one follows right after it.
    last: Option<VmStats>,
}

impl History {
    pub fn add(&mut self, stats: VmStats) {
        let Some(elapsed) = self.last.map_or(Some(Duration::ZERO), |last| {
            let elapsed = stats.time.checked_duration_since(last.time)?;
            (!elapsed.is_zero()).then_some(elapsed)
        }) else {
            return;
        };
        let seconds = elapsed.as_secs_f64();
        let last = self.last.replace(stats);
        let speed = |get: fn(&VmStats) -> Option<u64>| {
            // It gets smaller when a device was unplugged.
            let more = get(&stats)?.checked_sub(get(last.as_ref()?)?)?;
            Some(more as f64 / seconds)
        };
        self.points.push_back(Point {
            time: stats.time,
            is_first: last.is_none(),
            cpu: speed(|stats| stats.cpu_time.map(|time| time.as_nanos() as u64))
                .map(|nanoseconds| nanoseconds / 1e9),
            memory: stats.memory,
            disk_read: speed(|stats| stats.disk_read),
            disk_written: speed(|stats| stats.disk_written),
            received: speed(|stats| stats.received),
            sent: speed(|stats| stats.sent),
        });
        // One more, so that the line starts at the edge.
        while let Some(second) = self.points.get(1)
            && stats.time - second.time >= SPAN
        {
            self.points.pop_front();
        }
    }

    /// Nobody measures for a while.
    pub fn pause(&mut self) {
        self.last = None;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn points(&self) -> Vec<Point> {
        self.points.iter().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_come_from_two_measurements() {
        let start = Instant::now();
        let at = |seconds: u64, cpu: u64, read: u64| VmStats {
            cpu_time: Some(Duration::from_secs(cpu)),
            disk_read: Some(read),
            ..VmStats::new(start + Duration::from_secs(seconds))
        };
        let mut history = History::default();
        history.add(at(0, 100, 5000));
        history.add(at(2, 103, 7000));
        // Measured twice at the same time.
        history.add(at(2, 103, 7000));
        // A disk was unplugged.
        history.add(at(4, 103, 10));
        let points = history.points();
        let get = |index: usize| (points[index].cpu, points[index].disk_read);
        assert_eq!(get(0), (None, None));
        assert_eq!(get(1), (Some(1.5), Some(1000.0)));
        assert_eq!(get(2), (Some(0.0), None));
        assert_eq!(points.len(), 3);

        history.pause();
        history.add(at(10, 200, 20));
        let last = *history.points().last().unwrap();
        assert!(last.is_first && last.cpu.is_none());
    }

    #[test]
    fn only_the_last_minute_stays() {
        let start = Instant::now();
        let mut history = History::default();
        for second in 0..200 {
            history.add(VmStats::new(start + Duration::from_secs(second)));
        }
        let points = history.points();
        assert_eq!(points.len(), 61);
        assert_eq!(points[60].time - points[0].time, SPAN);
        // After a break, the old ones are gone.
        history.pause();
        history.add(VmStats::new(start + Duration::from_secs(1000)));
        assert_eq!(history.points().len(), 2);
        history.add(VmStats::new(start + Duration::from_secs(1061)));
        assert_eq!(history.points().len(), 2);
    }
}
