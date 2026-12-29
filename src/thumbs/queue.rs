//! Видимые карточки получают пиксели в первую очередь. Остальная папка
//! прогревает кэш по порядку, не отправляя изображения в очередь окна.

use super::*;
use std::collections::{HashSet, VecDeque};

pub(super) enum Request {
    Start(ThumbJob),
    Show(u64, Vec<PathBuf>),
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Progress {
    pub generation: u64,
    pub total: usize,
    pub done: usize,
    pub hits: usize,
    pub rendered: usize,
    pub unavailable: bool,
}

#[derive(Default)]
pub(super) struct Queue {
    pub progress: Progress,
    pub bg: [f64; 3],
    rest: VecDeque<PathBuf>,
    priority: VecDeque<PathBuf>,
    sent: HashSet<PathBuf>,
    completed: HashSet<PathBuf>,
}

impl Queue {
    pub fn update(&mut self, request: Request) {
        match request {
            Request::Start(ThumbJob { generation, bg, paths }) => {
                *self = Self {
                    progress: Progress { generation, total: paths.len(), ..Default::default() },
                    bg,
                    rest: paths.into(),
                    ..Default::default()
                };
            }
            Request::Show(generation, paths) if generation == self.progress.generation => {
                // Сообщение содержит весь текущий диапазон, в том числе
                // частично совпадающий со старым при прокрутке на одну строку.
                let visible: HashSet<_> = paths.iter().collect();
                self.sent.retain(|p| visible.contains(p));
                self.priority = paths.into_iter().filter(|p| !self.sent.contains(p)).collect();
            }
            Request::Show(..) => {}
        }
    }

    pub fn next(&mut self) -> Option<(PathBuf, bool)> {
        if let Some(path) = self.priority.pop_front() {
            self.sent.insert(path.clone());
            return Some((path, true));
        }
        while let Some(path) = self.rest.pop_front() {
            if !self.completed.contains(&path) {
                return Some((path, false));
            }
        }
        None
    }

    pub fn complete(&mut self, path: &Path, visible: bool) -> bool {
        if self.progress.total == 0 {
            // После очистки работаем только с текущим диапазоном.
            return visible && self.priority.is_empty();
        }
        let first = self.completed.insert(path.to_owned());
        if first {
            self.progress.done += 1;
        }
        let done = self.progress.done;
        done >= self.progress.total
            || (first && (done == 1 || done.is_multiple_of(16)))
            || (visible && self.priority.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(indices: &[usize]) -> Vec<PathBuf> {
        indices.iter().map(|i| PathBuf::from(format!("{i}.obj"))).collect()
    }

    #[test]
    fn scroll_does_not_restart_the_directory_or_resend_retained_images() {
        let mut q = Queue::default();
        let files = (0..300).collect::<Vec<_>>();
        q.update(Request::Start(ThumbJob { generation: 4, bg: [1.; 3], paths: paths(&files) }));
        let take = |q: &mut Queue, i, show| {
            let (path, visible) = q.next().unwrap();
            assert_eq!((path.clone(), visible), (paths(&[i])[0].clone(), show));
            q.complete(&path, visible);
        };
        take(&mut q, 0, false);
        q.update(Request::Show(4, paths(&[298, 299])));
        take(&mut q, 298, true);
        q.update(Request::Show(4, paths(&[297, 298, 299])));
        take(&mut q, 297, true);
        take(&mut q, 299, true);
        for i in 1..297 {
            take(&mut q, i, false);
        }
        assert!(q.next().is_none());
        assert_eq!(q.progress.done, 300);
        q.update(Request::Show(4, paths(&[0])));
        take(&mut q, 0, true);
        assert_eq!(q.progress.done, 300);
        q.update(Request::Start(ThumbJob { generation: 5, bg: [0.; 3], paths: vec![] }));
        q.update(Request::Show(4, paths(&[1, 2])));
        assert!(q.next().is_none());
        assert_eq!(q.progress.total, 0);
        q.update(Request::Show(5, paths(&[299])));
        take(&mut q, 299, true);
        assert_eq!((q.progress.done, q.progress.total), (0, 0));
        assert!(q.next().is_none());
    }
}
