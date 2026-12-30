//! Последняя проверка папки. Пути и правила фиксируются один раз, содержимое
//! каждой модели — только когда до неё дошла очередь общего потока анализа.

use super::{Evaluation, Failure, Profile, Review, Source, analyze, file_name, reader, report};
use crate::asset::Status;
use crate::{files, resources};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod export;
pub use export::Export;

/// Срез уже отобранных карточек. Отбор не читает каталог повторно.
#[derive(Default)]
pub struct Scope {
    paths: Vec<PathBuf>,
    pub excluded: usize,
}

impl Scope {
    pub fn eligible(root: &Path, path: &Path) -> bool {
        path.parent() == Some(root) && reader(path).is_some()
    }

    pub fn from_grid(root: &Path, entries: &[files::Entry], matches: &[usize], favorites: bool) -> Self {
        let mut scope = Self::default();
        if !favorites {
            for entry in matches.iter().filter_map(|&i| entries.get(i)) {
                if Self::eligible(root, &entry.path) {
                    scope.paths.push(entry.path.clone());
                } else {
                    scope.excluded += 1;
                }
            }
        }
        scope
    }

    pub fn included(&self) -> usize {
        self.paths.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metrics {
    pub instance_triangles: u64,
    pub estimated: bool,
    pub texture_memory: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Issue {
    pub code: String,
    ru: String,
    en: String,
}

impl Issue {
    pub fn reason(&self, ru: bool) -> &str {
        if ru { &self.ru } else { &self.en }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    pub status: Status,
    pub errors: usize,
    pub warnings: usize,
    pub skipped: usize,
    pub metrics: Option<Metrics>,
    pub issue: Option<Issue>,
    pub fingerprint: Option<u64>,
}

impl Outcome {
    pub fn complete(&self) -> bool {
        self.skipped == 0
    }

    fn from_review(review: &Review, profile: &Profile, fingerprint: Option<u64>) -> Self {
        let evaluation = Evaluation::new(review, profile);
        let status = evaluation.status();
        let issue =
            evaluation.rows.iter().find(|row| row.status == status && status != Status::Passed).map(|row| Issue {
                code: report::public(&row.code).to_owned(),
                ru: report::reason(row, true).to_owned(),
                en: report::reason(row, false).to_owned(),
            });
        let m = &review.report.metrics;
        Self {
            status,
            errors: evaluation.errors,
            warnings: evaluation.warnings,
            skipped: evaluation.skipped,
            metrics: review.available.then_some(Metrics {
                instance_triangles: m.instance_triangles,
                estimated: m.estimated,
                texture_memory: m.texture_memory,
            }),
            issue,
            fingerprint,
        }
    }
}

fn check(path: &Path, profile: &Profile, cancelled: &dyn Fn() -> bool) -> Option<Outcome> {
    // Никогда не открываем оригинал через запасной путь prepare_direct.
    reader(path)?;
    let (failure, snapshot) = match resources::prepare_for_view(path, cancelled) {
        Ok(snapshot) => (None, Some(snapshot)),
        Err(_) if cancelled() => return None,
        Err(error) => (Some(Failure::from(error.kind)), error.partial),
    };
    evaluate(Source::new(0, path, failure, snapshot), profile, cancelled)
}

fn evaluate(source: Source, profile: &Profile, cancelled: &dyn Fn() -> bool) -> Option<Outcome> {
    let fingerprint = source.snapshot.as_ref().and_then(resources::Snapshot::copy_fingerprint);
    let review = analyze(&source, cancelled)?;
    drop(source);
    let result = Outcome::from_review(&review, profile, fingerprint);
    (!cancelled()).then_some(result)
}

#[derive(Debug)]
pub struct Model {
    pub path: PathBuf,
    pub result: Option<Outcome>,
}

impl Model {
    pub fn name(&self) -> String {
        file_name(&self.path)
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub processed: usize,
    pub passed: usize,
    pub errors: usize,
    pub warnings: usize,
    pub skipped: usize,
}

impl Counts {
    fn change(&mut self, result: &Outcome, add: bool) {
        let adjust = |count: &mut usize, included| {
            if included {
                if add { *count += 1 } else { *count -= 1 }
            }
        };
        adjust(&mut self.processed, true);
        adjust(&mut self.passed, result.status == Status::Passed);
        adjust(&mut self.errors, result.errors > 0);
        adjust(&mut self.warnings, result.warnings > 0);
        adjust(&mut self.skipped, result.skipped > 0);
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Errors,
    Warnings,
    Skipped,
    Passed,
    Unprocessed,
}

impl Filter {
    pub const ALL: [Self; 6] =
        [Self::All, Self::Errors, Self::Warnings, Self::Skipped, Self::Passed, Self::Unprocessed];

    fn matches(self, model: &Model, query: &str) -> bool {
        let included = match (self, &model.result) {
            (Self::All, _) | (Self::Unprocessed, None) => true,
            (Self::Errors, Some(row)) => row.errors > 0,
            (Self::Warnings, Some(row)) => row.warnings > 0,
            (Self::Skipped, Some(row)) => row.skipped > 0,
            (Self::Passed, Some(row)) => row.status == Status::Passed,
            _ => false,
        };
        included && files::matches_query(&model.path, query)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Ticket {
    pub run: u64,
    pub index: usize,
    operation: u64,
}

pub(super) struct Job {
    pub ticket: Ticket,
    pub path: PathBuf,
    pub profile: Profile,
}

impl Job {
    pub fn execute(&self, cancelled: &dyn Fn() -> bool) -> Reply {
        Reply { ticket: self.ticket, result: check(&self.path, &self.profile, cancelled) }
    }
}

pub(super) struct Reply {
    pub ticket: Ticket,
    pub result: Option<Outcome>,
}

/// Внутренние данные запуска не зависят от смены режима, папки или профиля окна.
pub struct Run {
    pub id: u64,
    pub root: PathBuf,
    pub search: String,
    pub profile: Profile,
    pub fallback: bool,
    models: Arc<Vec<Model>>,
    counts: Counts,
    pending: Option<Ticket>,
    operation: u64,
    stopping: bool,
    interrupted: bool,
    filter: Filter,
    query: String,
    visible: Vec<usize>,
    selected: Option<usize>,
}

impl Run {
    pub fn start(
        service: &super::Service,
        id: u64,
        root: PathBuf,
        search: String,
        scope: Scope,
        profile: Option<Profile>,
    ) -> Option<Self> {
        if scope.paths.is_empty() {
            return None;
        }
        let mut run = Self::new(id, root, search, scope, profile);
        run.send(0, service).then_some(run)
    }

    fn new(id: u64, root: PathBuf, search: String, scope: Scope, profile: Option<Profile>) -> Self {
        let visible = (0..scope.paths.len()).collect();
        let models = scope.paths.into_iter().map(|path| Model { path, result: None }).collect();
        Self {
            id,
            root,
            search,
            profile: profile.unwrap_or_default(),
            fallback: profile.is_none(),
            models: Arc::new(models),
            counts: Counts::default(),
            pending: None,
            operation: 0,
            stopping: false,
            interrupted: false,
            filter: Filter::All,
            query: String::new(),
            visible,
            selected: Some(0),
        }
    }

    pub fn models(&self) -> &[Model] {
        &self.models
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    pub fn remaining(&self) -> usize {
        self.models.len() - self.counts.processed
    }

    pub fn current(&self) -> Option<usize> {
        self.pending.map(|ticket| ticket.index)
    }

    pub fn stopping(&self) -> bool {
        self.stopping
    }

    pub fn interrupted(&self) -> bool {
        self.interrupted
    }

    pub fn filter(&self) -> Filter {
        self.filter
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn visible(&self) -> &[usize] {
        &self.visible
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn select(&mut self, index: usize) {
        if self.visible.binary_search(&index).is_ok() {
            self.selected = Some(index);
        }
    }

    pub fn show(&mut self, filter: Filter, query: String) {
        self.filter = filter;
        self.query = query;
        self.visible.clear();
        self.visible
            .extend(self.models.iter().enumerate().filter_map(|(i, m)| filter.matches(m, &self.query).then_some(i)));
        self.adjust_selection();
    }

    fn adjust_selection(&mut self) {
        let pos = self.visible.partition_point(|&i| i < self.selected.unwrap_or(0));
        self.selected = self.visible.get(pos).or(self.visible.last()).copied();
    }

    fn replace(&mut self, index: usize, result: Outcome) {
        // Во время выгрузки сводка доступна только для чтения.
        let model = &mut Arc::get_mut(&mut self.models).expect("export in progress")[index];
        self.counts.change(&result, true);
        if let Some(previous) = model.result.replace(result) {
            self.counts.change(&previous, false);
        }
        match (self.visible.binary_search(&index), self.filter.matches(model, &self.query)) {
            (Ok(pos), false) => {
                self.visible.remove(pos);
            }
            (Err(pos), true) => self.visible.insert(pos, index),
            _ => return,
        }
        self.adjust_selection();
    }

    fn send(&mut self, index: usize, service: &super::Service) -> bool {
        self.operation = self.operation.wrapping_add(1);
        let ticket = Ticket { run: self.id, index, operation: self.operation };
        let job = Job { ticket, profile: self.profile, path: self.models[index].path.clone() };
        self.interrupted = !service.submit_folder(job);
        self.pending = (!self.interrupted).then_some(ticket);
        self.pending.is_some()
    }

    pub fn recheck(&mut self, index: usize, service: &super::Service) -> bool {
        self.pending.is_none()
            && Arc::strong_count(&self.models) == 1
            && self.models.get(index).is_some_and(|m| m.result.is_some())
            && self.send(index, service)
    }

    pub fn cancel(&mut self, service: &super::Service) {
        if let Some(ticket) = self.pending
            && !self.stopping
        {
            self.stopping = true;
            if service.remove_folder(ticket) {
                self.accept(Reply { ticket, result: None }, service);
            }
        }
    }

    pub fn receive(&mut self, service: &super::Service) {
        use std::sync::mpsc::TryRecvError;
        loop {
            match service.folder_done.try_recv() {
                Ok(reply) => {
                    let current = self.pending == Some(reply.ticket);
                    self.accept(reply, service);
                    if current && !service.stopped() {
                        break;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.pending.take().is_some() {
                        self.interrupted = !self.stopping;
                        self.stopping = false;
                    }
                    break;
                }
            }
        }
    }

    fn accept(&mut self, reply: Reply, service: &super::Service) {
        if self.pending != Some(reply.ticket) {
            return;
        }
        self.pending = None;
        if std::mem::take(&mut self.stopping) {
            return;
        }
        let Some(result) = reply.result else {
            self.interrupted = true;
            return;
        };
        let i = reply.ticket.index;
        let retry = self.models[i].result.is_some();
        self.replace(i, result);
        if !retry && i + 1 < self.models.len() {
            self.send(i + 1, service);
        }
    }
}

#[cfg(test)]
mod tests;
