//! Источник сетки не меняет соседей открытой модели. Результаты чтения
//! каталога, избранного и кэша приходят из фона независимо друг от друга.

use super::*;
use anvil_gpui::gpui::{ScrollStrategy, UniformListScrollHandle};
use faska::library::{CacheStats, Error, Favorites, ThumbCache, default_profile_dir};

pub(super) const CANCEL_CLEAR: usize = 270;
pub(super) const MAX_VISIBLE: usize = 160;

#[derive(Default)]
pub(super) struct Library {
    pub favorites: bool,
    pub saved: Vec<files::Entry>,
    pub folders: HashMap<PathBuf, String>,
    pub unavailable: HashSet<PathBuf>,
    pub busy: bool,
    pub error: Option<Error>,
    pub matches: Vec<usize>,
    pub eligible: usize,
    pub directory_id: u64,
    pub reading: bool,
    pub columns: usize,
    pub scroll: UniformListScrollHandle,
    pub strip_from: usize,
    pub strip_count: usize,
    pub cache_open: bool,
    pub cache_explain: bool,
    pub confirm_clear: bool,
    pub cache_busy: bool,
    pub clearing: bool,
    pub cache_error: bool,
    pub stats: Option<CacheStats>,
    pub progress: crate::thumbs::Progress,
    pub visible: Vec<PathBuf>,
    pub release: Vec<RasterIcon>,
}

/// У одноимённых файлов бывает одинаковой и последняя папка. Сравним
/// соседей в порядке от имени к корню, пока пути не станут различимыми.
fn folder_labels(list: &[files::Entry]) -> HashMap<PathBuf, String> {
    let mut paths: Vec<_> = list
        .iter()
        .map(|entry| {
            let parts: Vec<_> =
                entry.path.components().rev().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
            (parts, &entry.path)
        })
        .collect();
    paths.sort_unstable();
    let mut labels = HashMap::new();
    for (i, (parts, path)) in paths.iter().enumerate() {
        let common = |other: usize| {
            paths.get(other).map(|(b, _)| parts.iter().zip(b).take_while(|(a, b)| a == b).count()).unwrap_or(0)
        };
        let count = common(i.wrapping_sub(1)).max(common(i + 1)).max(1);
        let Some(parent) = path.parent() else { continue };
        let label = if count >= parts.len().saturating_sub(2) {
            parent.to_path_buf()
        } else {
            parent.components().skip(parts.len().saturating_sub(count + 1)).collect()
        };
        labels.insert((*path).clone(), label.display().to_string());
    }
    labels
}

impl Viewer {
    pub(super) fn showing_favorites(&self) -> bool {
        self.mode == Mode::Folder && self.library.favorites
    }

    pub(super) fn entries(&self) -> &[files::Entry] {
        if self.showing_favorites() { &self.library.saved } else { &self.folder_entries }
    }

    pub(super) fn matched(&self, index: usize) -> Option<&files::Entry> {
        self.entries().get(*self.library.matches.get(index)?)
    }

    pub(super) fn favorite_target(&self) -> Option<&Path> {
        if self.mode == Mode::Folder {
            self.matched(self.folder_sel).map(|e| e.path.as_path())
        } else {
            self.selected_scene().map(|s| s.path.as_path())
        }
    }

    pub(super) fn is_favorite(&self, path: &Path) -> bool {
        self.library.saved.iter().any(|e| e.path == path)
    }

    pub(super) fn scroll_to_selection(&self) {
        if !self.library.matches.is_empty() {
            let index = self.folder_sel / self.library.columns.max(1);
            self.library.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
    }

    pub(super) fn scroll_strip_to_active(&mut self) {
        let Some(index) = self.active_path().and_then(|p| self.siblings.iter().position(|s| s == p)) else {
            self.library.strip_from = 0;
            return;
        };
        let count = self.library.strip_count.max(1);
        if !(self.library.strip_from..self.library.strip_from + count).contains(&index) {
            self.library.strip_from = index.saturating_sub(count / 2);
        }
    }

    pub(super) fn reset_folder_selection(&mut self) {
        let entries = self.entries();
        let indices: Vec<_> = entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| files::matches_query(&e.path, &self.query).then_some(i))
            .collect();
        self.folder_sel =
            self.active_path().and_then(|p| indices.iter().position(|&i| entries[i].path == p)).unwrap_or(0);
        self.library.eligible = self.folder.as_ref().filter(|_| !self.showing_favorites()).map_or(0, |root| {
            indices
                .iter()
                .filter(|&&i| faska::review::folder::Scope::eligible(root, &self.folder_entries[i].path))
                .count()
        });
        self.library.matches = indices;
        self.scroll_to_selection();
    }

    /// Не сбрасываем выбранную соседнюю карточку при удалении записи.
    pub(super) fn read_favorites(&mut self, edit: Option<(PathBuf, bool)>, cx: &mut Context<Self>) {
        if self.closing || self.library.busy {
            return;
        }
        self.library.busy = true;
        self.library.error = None;
        let changed = edit.is_some();
        let live = self.worker.event_sender();
        let work = cx.background_executor().spawn(async move {
            let _live = live;
            let profile = default_profile_dir().ok_or(Error::InvalidPath)?;
            let store = Favorites::new(profile);
            if let Some((path, add)) = edit {
                if add {
                    store.add(&path)?;
                } else {
                    store.remove(&path)?;
                }
            }
            let mut list = Vec::new();
            let mut missing = HashSet::new();
            for path in store.list()? {
                let bytes = match path.metadata() {
                    Ok(m) if m.is_file() => m.len(),
                    _ => {
                        missing.insert(path.clone());
                        0
                    }
                };
                list.push(files::Entry { path, bytes });
            }
            let folders = folder_labels(&list);
            Ok((list, missing, folders))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |v, cx| {
                if v.closing {
                    return;
                }
                v.library.busy = false;
                match result {
                    Ok((list, missing, folders)) => {
                        v.library.saved = list;
                        v.library.folders = folders;
                        v.library.unavailable = missing;
                        if v.showing_favorites() {
                            let sel = v.folder_sel;
                            v.reset_folder_selection();
                            if changed {
                                v.folder_sel = sel.min(v.library.matches.len().saturating_sub(1));
                                v.scroll_to_selection();
                            }
                            v.queue_thumbnails();
                        }
                    }
                    Err(error) => v.library.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn toggle_favorite(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.favorite_target() {
            self.read_favorites(Some((path.to_owned(), !self.is_favorite(path))), cx);
        }
    }

    pub(super) fn refresh_library(&mut self, cx: &mut Context<Self>) {
        self.read_favorites(None, cx);
        if self.showing_favorites() {
            self.reset_folder_selection();
            // При ошибке повторного чтения последний список остаётся доступным.
            self.queue_thumbnails();
        } else if let Some(path) = self.active_path().map(Path::to_owned) {
            self.folder = None;
            self.index_folder(&path, cx);
        } else {
            self.reset_folder_selection();
            self.queue_thumbnails();
        }
    }

    pub(super) fn choose_source(&mut self, saved: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.batch.page = batch::Page::Grid;
        self.batch.explain = false;
        self.library.confirm_clear = false;
        self.library.favorites = saved;
        self.query.clear();
        self.search.update(cx, |field, cx| field.set_value("", w, cx));
        self.search_applied = None;
        if self.mode == Mode::Folder {
            self.refresh_library(cx);
            w.focus(&self.search_focus, cx);
        } else {
            self.set_mode(Mode::Folder, w, cx);
        }
        cx.notify();
    }

    pub(super) fn cache_operation(&mut self, clear: bool, cx: &mut Context<Self>) {
        if self.library.cache_busy || self.closing {
            return;
        }
        self.library.cache_busy = true;
        self.library.clearing = clear;
        self.library.confirm_clear = false;
        if clear {
            // Не заполняем только что очищенный кэш старой очередью. Уже
            // показанные карточки в памяти остаются до следующей прокрутки.
            self.thumb_generation += 1;
            self.library.progress = Default::default();
            if let Some(service) = &self.thumb_service {
                service.queue(self.thumb_generation, self.thumb_bg, vec![]);
            }
        }
        let live = self.worker.event_sender();
        let task = cx.background_executor().spawn(async move {
            let _live = live;
            let cache = ThumbCache::new(default_profile_dir().ok_or(Error::InvalidPath)?);
            if clear {
                cache.clear()?;
            }
            cache.stats()
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                if v.closing {
                    return;
                }
                v.library.cache_busy = false;
                v.library.clearing = false;
                v.library.cache_error = result.is_err();
                v.library.stats = result.ok();
                if clear && v.library.progress.total != 0 {
                    v.queue_thumbnails();
                } else if clear {
                    // Очистка могла прервать построение уже видимых карточек.
                    // Следующий показ дозапросит пропуски только в память.
                    v.library.visible.clear();
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn queue_thumbnails(&mut self) {
        if self.closing {
            return;
        }
        self.thumb_generation += 1;
        self.library.visible.clear();
        self.library.release.extend(self.thumbs.drain().map(|(_, image)| image));
        self.thumb_failed.clear();
        let paths = self.entries().iter().map(|e| e.path.clone()).collect::<Vec<_>>();
        let generation = self.thumb_generation;
        self.library.progress = crate::thumbs::Progress { generation, total: paths.len(), ..Default::default() };
        if self.library.clearing {
            return;
        }
        if self.thumb_service.is_none() && !paths.is_empty() && !self.version.is_empty() {
            self.thumb_service = Some(ThumbService::spawn(
                self.worker.event_sender(),
                self.version.clone(),
                default_profile_dir().map(ThumbCache::new),
            ));
        }
        if let Some(service) = &self.thumb_service {
            service.queue(generation, self.thumb_bg, paths);
        }
    }

    pub(super) fn visible_cards(&mut self, paths: Vec<PathBuf>, w: &mut Window) {
        if self.closing || self.library.clearing || self.library.visible == paths {
            return;
        }
        let keep: HashSet<_> = paths.iter().collect();
        self.thumbs.retain(|p, image| {
            if keep.contains(p) {
                return true;
            }
            if let RasterIcon::Render(data) = image {
                let _ = w.drop_image(data.clone());
            }
            false
        });
        self.thumb_failed.retain(|p| keep.contains(p));
        if let Some(service) = &self.thumb_service {
            let pending = paths.iter().filter(|p| !self.thumbs.contains_key(*p)).cloned().collect();
            service.show(self.thumb_generation, pending);
        }
        self.library.visible = paths;
    }

    pub(super) fn library_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke;
        if self.mode == Mode::Folder && k.key == "escape" && self.library.cache_open {
            if self.library.confirm_clear {
                self.library.confirm_clear = false;
            } else if self.library.cache_explain {
                self.library.cache_explain = false;
            } else {
                self.library.cache_open = false;
                w.focus(&self.search_focus, cx);
            }
            cx.notify();
            return true;
        }
        if self.mode == Mode::Folder && k.key == "f5" {
            self.refresh_library(cx);
            return true;
        }
        if self.mode == Mode::Folder
            && k.key == "down"
            && w.focused(cx) == Some(self.search_focus.clone())
            && !self.library.matches.is_empty()
        {
            self.scroll_to_selection();
            w.focus(&self.focus[view::FOLDER], cx);
            cx.notify();
            return true;
        }
        if !k.modifiers.control || k.modifiers.alt || !matches!(k.key.as_str(), "d" | "D" | "в" | "В") {
            return false;
        }
        if k.modifiers.shift {
            self.choose_source(true, w, cx);
        } else {
            self.toggle_favorite(cx);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_model_and_immediate_folder_need_a_longer_label() {
        let files = [r"C:\Demo\Day\Models\a.glb", r"C:\Demo\Night\Models\a.glb", r"C:\Demo\Night\Models\b.glb"]
            .map(|s| files::Entry { path: s.into(), bytes: 1 });
        let labels = folder_labels(&files);
        assert_eq!(labels[&files[0].path], r"Day\Models");
        assert_eq!(labels[&files[1].path], r"Night\Models");
        assert_eq!(labels[&files[2].path], "Models");
    }
}
