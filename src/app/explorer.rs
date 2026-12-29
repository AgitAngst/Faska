//! Регистрация выполняется только по явной команде. Смена языка окна
//! не меняет уже установленную подпись в Проводнике.

use super::*;
use faska::shell::{self, ExplorerAction, ExplorerState, LanguageArg, RevealError, ShellError};

pub(super) const OPEN: usize = 278;
pub(super) const REVEAL: usize = 279;
pub(super) const REFRESH: usize = 280;
pub(super) const APPLY: usize = 281;
pub(super) const REMOVE: usize = 282;

#[derive(Default)]
pub(super) struct Explorer {
    pub state: Option<ExplorerState>,
    pub error: Option<ShellError>,
    pub applied: Option<ExplorerAction>,
    pub busy: bool,
    pub revealing: bool,
    pub reveal: Option<(PathBuf, RevealError)>,
}

impl Viewer {
    pub(super) fn explorer_action(&mut self, action: Option<ExplorerAction>, cx: &mut Context<Self>) {
        if self.closing || self.explorer.busy {
            return;
        }
        self.explorer.busy = true;
        self.explorer.applied = None;
        self.explorer.error = None;
        let language = if KitSettings::of(cx).language == Lang::Ru { LanguageArg::Ru } else { LanguageArg::En };
        let extensions = shell::supported_extensions(self.extensions.iter().map(String::as_str));
        // Завершить запись или её откат до выхода, даже если панель уже закрыли.
        let live = self.worker.event_sender();
        let work = cx.background_executor().spawn(async move {
            let _live = live;
            match shell::manage(action, language, &extensions) {
                Ok(state) => (Some(state), None),
                Err(error) => {
                    let state = action.and_then(|_| shell::manage(None, language, &[]).ok());
                    (state, Some(error))
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let (state, error) = work.await;
            let _ = this.update(cx, |v, cx| {
                v.explorer.busy = false;
                v.explorer.state = state;
                if error.is_none() {
                    v.explorer.applied = action;
                }
                v.explorer.error = error;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn reveal_file(&mut self, cx: &mut Context<Self>) {
        if self.closing || self.explorer.revealing {
            return;
        }
        // Показанная версия, даже если другая только грузится или была отклонена.
        let Some(path) = self.selected_scene().map(|scene| scene.path.clone()) else { return };
        self.explorer.revealing = true;
        self.explorer.reveal = None;
        let work = cx
            .background_executor()
            .spawn(async move { shell::reveal_in_explorer(&path).err().map(|error| (path, error)) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |v, cx| {
                v.explorer.revealing = false;
                v.explorer.reveal = result;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
