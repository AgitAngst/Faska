//! Подсветка не подменяет обычную композицию и не передаёт ей свою камеру.
use super::*;
use crate::render::Raster;
use surface::Error;

pub(super) struct Overlay<'w> {
    pub(super) request: HighlightRequest,
    raster: Raster<'w>,
}

impl Overlay<'_> {
    fn draw(&self, deck: &Deck, request: &HighlightRequest, alpha: bool) -> Option<()> {
        self.raster.highlight(&request.data, request.focus, deck.size, deck.view.background, alpha, deck.guides.scale)
    }

    pub(super) fn snapshot(&self, deck: &Deck, alpha: bool) -> Option<crate::f3d::Frame> {
        self.draw(deck, &self.request, alpha)?;
        self.raster.read(deck.size)
    }
}

impl Deck<'_> {
    pub fn freeze(&mut self, ticket: Ticket, latest: &Latest, trace: &mut Trace) {
        latest.publish_highlight(ticket, 0, || {
            if ticket.versions != self.stamp().versions || ticket.versions[ticket.side].is_none() {
                return;
            }
            // Поток обрабатывает эту команду между кадрами. Номер позы меняет
            // только успешный показ: даже в движении получаем последнюю позу.
            self.motion.player.playing = false;
            let _ = self.tx.send(Evt::Frozen { ticket, motion: Box::new(self.motion.clone()) });
            trace.log(
                "freeze",
                ticket.seq,
                format_args!(
                    "id={} side={:?} pose={} time={}",
                    ticket.id,
                    ticket.side,
                    self.motion.pose,
                    self.motion.player.time(ticket.side)
                ),
            );
        });
    }

    pub fn highlighted(&self) -> bool {
        self.highlight.is_some()
    }

    pub fn end_highlight(&mut self, trace: &mut Trace, seq: u64) -> bool {
        let Some(old) = self.highlight.take() else { return false };
        trace.log("end_highlight", seq, format_args!("id={}", old.request.stamp.ticket.id));
        true
    }

    pub fn show_highlight(
        &mut self,
        request: HighlightRequest,
        latest: &Latest,
        trace: &mut Trace,
        present: impl FnOnce() -> bool,
    ) -> bool {
        let stamp = request.stamp;
        let ticket = stamp.ticket;
        if latest.publish_highlight(ticket, stamp.revision, || ()).is_none() {
            return false;
        }
        let current = self.stamp();
        let focus = request.focus;
        let start = request.start;
        let mut next = None;
        let result = (|| -> Result<(), HighlightFailure> {
            if ticket.versions != current.versions
                || ticket.versions[ticket.side].is_none()
                || current.pose != Some(stamp.pose)
                || current.highlight.is_some_and(|s| s.ticket != ticket || s.revision >= stamp.revision)
            {
                return Err(HighlightFailure::Changed);
            }
            if let Some(overlay) = &self.highlight {
                if !Arc::ptr_eq(&overlay.request.data, &request.data) {
                    return Err(HighlightFailure::Changed);
                }
                overlay.draw(self, &request, false).ok_or(Error::Render)?;
            } else {
                let raster =
                    Raster::new(self.window, surface::Mode::Model, &Default::default()).ok_or(Error::Render)?;
                let overlay = Overlay { request: request.clone(), raster };
                overlay.draw(self, &request, false).ok_or(Error::Render)?;
                next = Some(overlay);
            }
            Ok(())
        })();
        // Одна граница публикации для отмены, смены файла, номера места и кадра.
        let mut active = latest.selection.lock().unwrap_or_else(|e| e.into_inner());
        if *active != Some((ticket, stamp.revision)) || latest.current() != ticket.seq {
            return false;
        }
        let result = result.and_then(|()| present().then_some(focus).ok_or(HighlightFailure::Surface(Error::Render)));
        if result.is_ok() {
            if let Some(next) = next {
                self.highlight = Some(next);
            } else if let Some(old) = &mut self.highlight {
                old.request = request;
            }
        } else {
            *active = current.highlight.map(|s| (s.ticket, s.revision));
        }
        drop(active);
        if result.is_ok() {
            trace.frame(ticket.seq, self.size, focus.camera);
        }
        trace.log(
            "highlight",
            ticket.seq,
            format_args!(
                "id={} rev={} side={:?} pose={} {:?} error={:?} elapsed_us={}",
                ticket.id,
                stamp.revision,
                ticket.side,
                stamp.pose,
                focus.choice,
                result.err(),
                start.elapsed().as_micros()
            ),
        );
        let _ = self.tx.send(Evt::Highlighted { stamp, result });
        result.is_ok()
    }

    pub fn redraw_highlight(&self, latest: &Latest, trace: &mut Trace) {
        let Some(h) = &self.highlight else { return };
        let stamp = h.request.stamp;
        let drawn = h.draw(self, &h.request, false).is_some();
        match latest.publish_highlight(stamp.ticket, stamp.revision, || drawn && self.window.present()) {
            Some(true) => trace.frame(stamp.ticket.seq, self.size, h.request.focus.camera),
            Some(false) => {
                let _ = self.tx.send(Evt::Highlighted { stamp, result: Err(Error::Render.into()) });
            }
            None => {}
        }
    }
}
