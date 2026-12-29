//! Проигрыватель с одной фазой для двух независимых временных шкал.
//! Кандидат хранится отдельно до успешного показа обеих поз.

use crate::compare::{Pair, Side};
use std::sync::Arc;
use std::time::Duration;

pub const MAX_CLIPS: usize = 4096;
pub const MAX_KEYS: usize = 2_000_000;

/// Ограничение читателя при обычном показе. Диагностика поверхности
/// вычисляет позу из исходных данных независимо от этого читателя.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelLimit {
    UnknownProperty,
    FbxMorph,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub count: usize,
    pub names: Arc<[String]>,
    pub limits: Arc<[Option<ChannelLimit>]>,
    pub selected: Arc<[usize]>,
    pub keys: Arc<[f64]>,
    pub start: f64,
    pub end: f64,
    pub unavailable: bool,
}

impl Track {
    pub fn range(&self) -> f64 {
        self.end - self.start
    }

    pub fn time(&self, phase: f64) -> f64 {
        if phase == 1. { self.end } else { (self.start + self.range() * phase).clamp(self.start, self.end) }
    }

    pub fn phase(&self, value: f64) -> f64 {
        if self.range() > 0. { ((value - self.start) / self.range()).clamp(0., 1.) } else { 0. }
    }

    pub fn with_times(mut self, range: [f64; 2], mut keys: Vec<f64>, use_keys: bool) -> Option<Self> {
        let [start, end] = range;
        if !start.is_finite()
            || !end.is_finite()
            || end < start
            || !(end - start).is_finite()
            || keys.len() > MAX_KEYS
            || keys.iter().any(|t| !t.is_finite())
        {
            return None;
        }
        keys.retain(|t| *t >= start && *t <= end);
        keys.sort_unstable_by(f64::total_cmp);
        keys.dedup();
        // У читателя glTF начало интервала SDK всегда равно нулю, даже
        // когда первый ключ выбранных каналов находится позже.
        let timed = use_keys && !keys.is_empty();
        self.start = if timed { keys[0] } else { start };
        self.end = if timed { *keys.last()? } else { end };
        self.keys = keys.into();
        self.unavailable = false;
        Some(self)
    }

    pub fn named(&self, i: usize) -> Option<&str> {
        self.names.get(i).map(String::as_str).filter(|n| !n.trim().is_empty())
    }

    pub fn selected_limit(&self) -> Option<(usize, ChannelLimit)> {
        self.selected.iter().find_map(|&id| self.limits.get(id)?.map(|limit| (id, limit)))
    }

    /// При повторном экспорте порядок клипов может измениться. Не переносим
    /// выбор по номеру, если нет однозначного соответствия имён.
    pub fn remap(&self, old: &Self) -> Option<Vec<usize>> {
        use std::collections::HashMap;
        let table = |names: &Arc<[String]>| {
            let mut index = HashMap::new();
            for (i, name) in names.iter().enumerate() {
                index.entry(name.clone()).and_modify(|v| *v = None).or_insert(Some(i));
            }
            index
        };
        let before = table(&old.names);
        let after = table(&self.names);
        let mut ids = Vec::new();
        for &i in old.selected.iter() {
            let name = old.named(i)?;
            if before.get(name)? != &Some(i) {
                return None;
            }
            ids.push((*after.get(name)?)?);
        }
        ids.sort_unstable();
        (!ids.is_empty()).then_some(ids)
    }

    pub fn neighbour(&self, time: f64, forward: bool) -> Option<f64> {
        let eps = f64::EPSILON * 16. * time.abs().max(1.);
        let at = if forward {
            self.keys.partition_point(|&v| v <= time + eps)
        } else {
            self.keys.partition_point(|&v| v < time - eps).checked_sub(1)?
        };
        self.keys.get(at).copied()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    Once,
    #[default]
    Loop,
    Bounce,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Removed,
    Unavailable,
    Selection,
    Frame,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Play(bool),
    Stop,
    Seek(f64),
    Phase(f64),
    Step(bool),
    Key(bool),
    Fps(u32),
    Speed(f64),
    Reverse(bool),
    Repeat(Repeat),
    Select(Side, Vec<usize>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    pub tracks: Pair<Track>,
    pub leader: Side,
    pub phase: f64,
    pub playing: bool,
    pub reverse: bool,
    pub repeat: Repeat,
    pub fps: u32,
    pub speed: f64,
    pub problem: Option<Problem>,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            tracks: Pair::default(),
            leader: Side::A,
            phase: 0.,
            playing: false,
            reverse: false,
            repeat: Repeat::Loop,
            fps: 25,
            speed: 1.,
            problem: None,
        }
    }
}

impl Player {
    pub fn active(&self) -> &Track {
        &self.tracks[self.leader]
    }

    pub fn time(&self, side: Side) -> f64 {
        self.tracks[side].time(self.phase)
    }

    pub fn swap(&mut self) {
        self.tracks.swap();
        self.leader = self.leader.other();
    }

    pub fn choose_leader(&mut self, paired: bool) {
        if !paired {
            self.leader = Side::A;
        } else if self.active().range() <= 0. && self.tracks[self.leader.other()].range() > 0. {
            self.leader = self.leader.other();
        }
        if self.active().range() <= 0. {
            self.playing = false;
        }
    }

    pub fn command(&mut self, action: &Action) -> bool {
        let track = self.active();
        let time = track.time(self.phase);
        match *action {
            Action::Play(play) if !play || track.range() > 0. => {
                if play && !self.playing && (self.phase == 1. && !self.reverse || self.phase == 0. && self.reverse) {
                    self.phase = 1. - self.phase;
                }
                self.playing = play;
            }
            Action::Stop => {
                self.playing = false;
                self.phase = 0.;
            }
            Action::Seek(t) if t.is_finite() && (track.start..=track.end).contains(&t) => self.phase = track.phase(t),
            Action::Phase(fraction) if (0.0..=1.0).contains(&fraction) => self.phase = fraction,
            Action::Step(forward) if track.range() > 0. => {
                self.phase = track.phase(time + if forward { 1. } else { -1. } / f64::from(self.fps));
                self.playing = false;
            }
            Action::Key(forward) => {
                let Some(value) = track.neighbour(time, forward) else { return false };
                self.phase = track.phase(value);
                self.playing = false;
            }
            Action::Fps(fps @ 1..=1000) => self.fps = fps,
            Action::Speed(speed) if (0.25..=4.).contains(&speed) => self.speed = speed,
            Action::Reverse(reverse) => self.reverse = reverse,
            Action::Repeat(mode) => self.repeat = mode,
            _ => return false,
        }
        self.problem = None;
        true
    }

    pub fn advance(&mut self, elapsed: Duration) {
        let span = self.active().range();
        if !self.playing || span <= 0. || elapsed.is_zero() {
            return;
        }
        let step = elapsed.as_secs_f64() * self.speed / span;
        if !step.is_finite() {
            self.playing = false;
            self.problem = Some(Problem::Frame);
            return;
        }
        let next = if self.reverse { self.phase - step } else { self.phase + step };
        match self.repeat {
            Repeat::Once => {
                self.phase = next.clamp(0., 1.);
                self.playing = next > 0. && next < 1.;
            }
            Repeat::Loop => self.phase = next.rem_euclid(1.),
            Repeat::Bounce => {
                let unfolded = if self.reverse { 2. - self.phase } else { self.phase };
                let folded = (unfolded + step).rem_euclid(2.);
                self.reverse = folded >= 1.;
                self.phase = if self.reverse { 2. - folded } else { folded };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player() -> Player {
        let a = Track::default().with_times([0., 3.], vec![3., 1., 1.5, 1.5], true).unwrap();
        let b = Track::default().with_times([4., 8.], vec![], false).unwrap();
        Player { tracks: Pair(a, b), ..Default::default() }
    }

    #[test]
    fn phase_follows_file_through_swap_and_static_track() {
        let mut p = player();
        assert!(p.command(&Action::Seek(2.)));
        assert_eq!(p.time(Side::B), 6.);
        p.swap();
        assert_eq!((p.time(Side::A), p.time(Side::B)), (6., 2.));
        assert_eq!(p.leader, Side::B);
        p.tracks.1 = Track::default();
        p.choose_leader(true);
        assert_eq!(p.leader, Side::A);
        assert_eq!(p.time(Side::B), 0.);
        p.tracks.0 = Track::default().with_times([0., 4.], vec![4.], true).unwrap();
        p.choose_leader(false);
        assert!(!p.command(&Action::Play(true)));
        assert_eq!(p.time(Side::A), 4.);
        for span in [[f64::NAN, 1.], [4., 2.], [-f64::MAX, f64::MAX]] {
            assert!(Track::default().with_times(span, vec![], false).is_none());
        }
    }

    #[test]
    fn irregular_keys_and_frame_rate() {
        let mut p = player();
        p.tracks.0 = Track::default().with_times([2., 4.], vec![2., 2.53, 2.6, 2.6, 4.], true).unwrap();
        assert!(p.command(&Action::Seek(2.5)));
        assert!(p.command(&Action::Step(true)));
        assert!((p.time(Side::A) - 2.54).abs() < 1e-12);
        assert!(p.command(&Action::Key(true)));
        assert_eq!(p.time(Side::A), 2.6);
        assert!(p.command(&Action::Key(false)));
        assert_eq!(p.time(Side::A), 2.53);
        assert!(p.command(&Action::Step(false)));
        assert!((p.time(Side::A) - 2.49).abs() < 1e-12);
        assert!(!p.command(&Action::Fps(0)));
        assert!(!p.command(&Action::Phase(f64::NAN)));
        assert!(!p.command(&Action::Seek(1.)));
    }

    #[test]
    fn elapsed_time_and_multiple_reflections() {
        let mut p = player();
        p.command(&Action::Speed(2.));
        p.command(&Action::Play(true));
        p.advance(Duration::from_millis(500));
        assert_eq!(p.time(Side::A), 2.);
        p.command(&Action::Play(false));
        p.advance(Duration::from_secs(10));
        assert_eq!(p.phase, 0.5);
        p.command(&Action::Repeat(Repeat::Bounce));
        p.command(&Action::Play(true));
        p.advance(Duration::from_millis(5250));
        assert_eq!((p.phase, p.reverse), (0.25, true));
        p.advance(Duration::from_millis(250));
        assert_eq!((p.phase, p.reverse), (0., false));
        p.command(&Action::Speed(4.));
        p.command(&Action::Repeat(Repeat::Loop));
        p.advance(Duration::from_millis(1250));
        assert_eq!(p.phase, 0.5);
        p.command(&Action::Reverse(true));
        p.advance(Duration::from_millis(375));
        assert_eq!(p.phase, 0.75);
        p.command(&Action::Repeat(Repeat::Once));
        p.command(&Action::Speed(0.25));
        p.advance(Duration::from_secs(6));
        assert!(!p.playing);
        assert_eq!(p.phase, 0.);
        p.command(&Action::Play(true));
        assert_eq!(p.phase, 1.);
        p.command(&Action::Stop);
        assert!(!p.playing);
        assert_eq!(p.phase, 0.);
    }

    #[test]
    fn channel_warning_follows_selection() {
        let mut track = Track {
            count: 3,
            limits: Arc::from([None, Some(ChannelLimit::FbxMorph), Some(ChannelLimit::UnknownProperty)]),
            selected: Arc::from([0, 1, 2]),
            ..Default::default()
        };
        assert_eq!(track.selected_limit(), Some((1, ChannelLimit::FbxMorph)));
        track.selected = Arc::from([2]);
        assert_eq!(track.selected_limit(), Some((2, ChannelLimit::UnknownProperty)));
        track.selected = Arc::from([0]);
        assert_eq!(track.selected_limit(), None);
    }

    #[test]
    fn reload_matches_only_unambiguous_names() {
        let old = Track {
            count: 2,
            names: Arc::from(["Arm".into(), "Lift".into()]),
            selected: Arc::from([0]),
            ..Default::default()
        };
        let mut new = old.clone();
        new.names = Arc::from(["Lift".into(), "Arm".into()]);
        assert_eq!(new.remap(&old), Some(vec![1]));
        new.names = Arc::from(["Arm".into(), "Arm".into()]);
        assert!(new.remap(&old).is_none());
        new.names = Arc::from(["".into(), "Lift".into()]);
        assert!(new.remap(&old).is_none());
    }
}
