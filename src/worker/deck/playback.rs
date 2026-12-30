//! Запрос времени не меняет подтверждённое показом состояние. Если при смене
//! позы потеряли актуальность или не показали кадр, возвращаем оба движка.

use super::*;

fn gltf(source: &Snapshot) -> bool {
    source.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("glb") || e.eq_ignore_ascii_case("gltf"))
}

impl Deck<'_> {
    pub(super) fn prepare_track(
        &self,
        player: &mut Player,
        side: Side,
        layer: &Layer,
        source: &Snapshot,
        view: LoadView,
    ) -> Result<(), LoadError> {
        let engine = layer.engine().ok_or(LoadError::Display)?;
        let mut track = engine.track(source);
        let old = &self.motion.player.tracks[side];
        let restore = matches!(view, LoadView::RestoreMaterial(_));
        let reload = matches!(view, LoadView::Reload { .. }) && !old.selected.is_empty();
        let mut keep = false;
        let indices = if restore && !old.selected.is_empty() {
            old.selected.to_vec()
        } else if reload {
            if let Some(indices) = track.remap(old) {
                keep = true;
                indices
            } else {
                player.playing = false;
                player.phase = 0.;
                player.problem = Some(Problem::Removed);
                vec![0]
            }
        } else {
            vec![0]
        };
        if track.count != 0 {
            if let Some(next) = engine.select(track.clone(), &indices, gltf(source)) {
                track = next;
                if keep && track.range() > 0. {
                    player.phase = track.phase(self.motion.player.time(side));
                }
                engine.pose(track.time(player.phase));
                layer.invalidate();
            } else {
                track.unavailable = true;
            }
        }
        if restore && track.selected != old.selected {
            return Err(LoadError::Display);
        }
        if track.unavailable {
            player.problem = Some(Problem::Unavailable);
            player.playing = false;
        }
        player.tracks[side] = track;
        Ok(())
    }

    pub(super) fn pose(models: &Models, player: &Player, side: Side) -> Option<()> {
        if !player.tracks[side].selected.is_empty() {
            let model = models[side].as_ref()?;
            model.layer.engine()?.pose(player.time(side));
            model.layer.invalidate();
        }
        Some(())
    }

    fn select(&self, side: Side, indices: &[usize]) -> Option<Track> {
        let model = self.models[side].as_ref()?;
        let track = self.motion.player.tracks[side].clone();
        model.layer.invalidate();
        model.layer.engine()?.select(track, indices, gltf(&model.scene.source))
    }

    pub(super) fn report_motion(&self) {
        let _ = self.tx.send(Evt::Playback { versions: self.stamp().versions, motion: Box::new(self.motion.clone()) });
    }

    pub fn compare(&mut self, compare: Option<Comparison>) {
        let changed = compare.is_some() != self.comparison.is_some();
        self.comparison = compare;
        if changed {
            self.motion.player.choose_leader(compare.is_some() && self.models.1.is_some());
            self.report_motion();
        }
    }

    fn rollback(&self, selected: Option<Side>) {
        if let Some(side) = selected {
            let old = &self.motion.player.tracks[side].selected;
            if !old.is_empty() {
                self.select(side, old);
            }
        }
        for side in Side::BOTH {
            Self::pose(&self.models, &self.motion.player, side);
        }
    }

    pub fn playback(
        &mut self,
        action: Option<Action>,
        elapsed: Duration,
        latest: &Latest,
        seek: Option<u64>,
        trace: &mut Trace,
    ) -> bool {
        let mut next = self.motion.player.clone();
        let mut selection = None;
        let valid = match &action {
            Some(Action::Select(side, ids)) => {
                selection = Some(*side);
                if let Some(track) = self.select(*side, ids) {
                    next.tracks[*side] = track;
                    next.leader = *side;
                    next.choose_leader(self.comparison.is_some() && self.models.1.is_some());
                    next.phase = 0.;
                    next.playing = false;
                    next.problem = None;
                    true
                } else {
                    false
                }
            }
            Some(command) => next.command(command),
            None => {
                next.advance(elapsed);
                true
            }
        };
        let moved = next.phase != self.motion.player.phase || selection.is_some();
        let mut guides = self.guides;
        if moved {
            guides.line = None;
        }
        let rendered = valid
            && (!moved
                || (Side::BOTH.into_iter().all(|side| Self::pose(&self.models, &next, side).is_some())
                    && self.draw_with(&next, guides).is_some()));
        let result =
            latest.if_current(seek, || rendered && latest.current() != STOP && (!moved || self.window.present()));
        if result != Some(true) {
            if moved {
                self.rollback(selection);
            }
            if result.is_some() {
                self.motion.player.problem = Some(if valid { Problem::Frame } else { Problem::Selection });
                self.motion.player.playing = false;
                self.report_motion();
            }
            return false;
        }
        self.motion.player = next;
        if moved {
            self.guides = guides;
            self.motion.pose = self.motion.pose.wrapping_add(1);
            trace.frame(latest.current(), self.size, self.view.camera);
        }
        let player = &self.motion.player;
        trace.log(
            "playback",
            latest.current(),
            format_args!(
                "playing={} phase={} a={} b={} reverse={} fps={} rate={} repeat={:?} error={:?}",
                player.playing,
                player.phase,
                player.time(Side::A),
                player.time(Side::B),
                player.reverse,
                player.fps,
                player.speed,
                player.repeat,
                player.problem
            ),
        );
        self.report_motion();
        moved
    }
}
