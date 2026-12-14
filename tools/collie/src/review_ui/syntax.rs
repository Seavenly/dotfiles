use std::{
    path::Path,
    sync::{Arc, Mutex, OnceLock, mpsc},
};

use collie::review_diff::{Diff, FileDiff, Kind};
use rune::Span;
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

use crate::{theme, ui::color};

// Keep optional decoration bounded independently of the patch reader and term input.
const MAX_BYTES: usize = 96 * 1024;
const MAX_LINES: usize = 2048;
const MAX_LINE_BYTES: usize = 4096;
const CACHED_FILES: usize = 4;

type FileKey = (u64, usize);
type Tokens = Vec<Vec<Token>>;
type ColoredFile = (FileKey, Tokens);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ink {
    Comment,
    String,
    Literal,
    Keyword,
    Name,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Token {
    start: u16,
    end: u16,
    ink: Ink,
}

impl Token {
    fn span(self) -> Span {
        let ink = match self.ink {
            Ink::Comment => theme::SYNTAX_COMMENT,
            Ink::String => theme::SYNTAX_STRING,
            Ink::Literal => theme::SYNTAX_LITERAL,
            Ink::Keyword => theme::SYNTAX_KEYWORD,
            Ink::Name => theme::SYNTAX_NAME,
        };
        Span::new(self.start.into(), self.end.into()).color(color(ink))
    }
}

#[derive(Default)]
pub(super) struct Colorer {
    worker: Option<Worker>,
    requested: Option<FileKey>,
    revision: Option<u64>,
    colored: Vec<ColoredFile>,
}

struct Job {
    key: FileKey,
    patch: Arc<Diff>,
}

struct Worker {
    latest: Arc<Mutex<Option<Job>>>,
    signal: mpsc::SyncSender<()>,
    ready: mpsc::Receiver<ColoredFile>,
}

impl Colorer {
    pub(super) fn start(&mut self, wake: impl Fn() + Send + 'static) {
        let (signal, pending) = mpsc::sync_channel(1);
        let (deliver, ready) = mpsc::channel();
        let latest = Arc::new(Mutex::new(None::<Job>));
        let jobs = Arc::clone(&latest);
        let thread = std::thread::Builder::new()
            .name("review-syntax".into())
            .spawn(move || {
                while pending.recv().is_ok() {
                    let job = jobs.lock().expect("Review syntax work").take();
                    let Some(job) = job else { continue };
                    let tokens = color_file(&job.patch.files[job.key.1]);
                    if deliver.send((job.key, tokens)).is_err() {
                        break;
                    }
                    wake();
                }
            });
        if thread.is_ok() {
            self.worker = Some(Worker {
                latest,
                signal,
                ready,
            });
        }
    }

    pub(super) fn poll(&mut self, active: Option<(FileKey, &Arc<Diff>)>) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        let wanted = active.map(|(key, _)| key);
        if let Some((revision, _)) = wanted
            && self.revision != Some(revision)
        {
            self.revision = Some(revision);
            self.colored.clear();
        }
        if self.requested != wanted {
            self.requested = wanted;
            let cached =
                wanted.and_then(|key| self.colored.iter().position(|(file, _)| *file == key));
            if let Some(index) = cached {
                self.colored[index..].rotate_left(1);
            }
            let job = active.filter(|_| cached.is_none()).map(|(key, patch)| Job {
                key,
                patch: Arc::clone(patch),
            });
            let pending = job.is_some();
            *worker.latest.lock().expect("Review syntax work") = job;
            if pending {
                // A queued signal already covers the most recent file.
                let _ = worker.signal.try_send(());
            }
        }
        let mut changed = false;
        for (key, tokens) in worker.ready.try_iter() {
            if self.revision != Some(key.0) {
                continue;
            }
            self.colored.retain(|(file, _)| *file != key);
            changed |= !tokens.is_empty();
            self.colored.push((key, tokens));
            if self.colored.len() > CACHED_FILES {
                let (_, replaced) = self.colored.remove(0);
                changed |= !replaced.is_empty();
            }
        }
        changed && wanted.is_some()
    }

    pub(super) fn spans(&self, key: FileKey, line: usize) -> impl Iterator<Item = Span> + '_ {
        self.colored
            .iter()
            .find(|(file, _)| *file == key)
            .and_then(|(_, tokens)| tokens.get(line))
            .into_iter()
            .flatten()
            .map(|token| token.span())
    }
}

fn language<'a>(set: &'a SyntaxSet, path: &str) -> Option<&'a SyntaxReference> {
    let path = Path::new(path);
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| set.find_syntax_by_extension(name))
        .or_else(|| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .and_then(|ext| set.find_syntax_by_extension(ext))
        })
        .filter(|syntax| syntax.name != "Plain Text")
}

fn color_file(file: &FileDiff) -> Tokens {
    if file.binary
        || file.lines.len() > MAX_LINES
        || file
            .lines
            .iter()
            .any(|line| line.text.len() > MAX_LINE_BYTES)
        || file.lines.iter().map(|line| line.text.len()).sum::<usize>() > MAX_BYTES
    {
        return Vec::new();
    }
    static LANGUAGES: OnceLock<SyntaxSet> = OnceLock::new();
    let set = LANGUAGES.get_or_init(SyntaxSet::load_defaults_newlines);
    let before = language(set, file.old_path.as_deref().unwrap_or(&file.path));
    let after = language(set, &file.path);
    if before.is_none() && after.is_none() {
        return Vec::new();
    }
    let mut old = before.map(Parser::new);
    let mut new = after.map(Parser::new);
    let mut scratch = String::new();
    let mut rows = Vec::with_capacity(file.lines.len());
    for line in &file.lines {
        if line.kind == Kind::Hunk {
            // The unchanged text between hunks is absent. Each side starts a fresh context.
            old = before.map(Parser::new);
            new = after.map(Parser::new);
        }
        scratch.clear();
        scratch.push_str(&line.text);
        scratch.push('\n');
        let older = match (&mut old, line.kind) {
            (Some(reader), Kind::Context | Kind::Removed) => reader.line(&scratch, set),
            _ => Vec::new(),
        };
        rows.push(match (&mut new, line.kind) {
            (Some(reader), Kind::Context | Kind::Added) => reader.line(&scratch, set),
            _ => older,
        });
    }
    rows
}

struct Parser {
    parse: ParseState,
    scope: ScopeStack,
}

impl Parser {
    fn new(syntax: &SyntaxReference) -> Self {
        Self {
            parse: ParseState::new(syntax),
            scope: ScopeStack::new(),
        }
    }

    fn line(&mut self, source: &str, set: &SyntaxSet) -> Vec<Token> {
        let end = source.len() - 1;
        let mut colors = Vec::new();
        let Ok(changes) = self.parse.parse_line(source, set) else {
            return colors;
        };
        let mut start = 0;
        for (pos, change) in changes {
            let pos = pos.min(end);
            add_token(&mut colors, &self.scope, start, pos);
            start = pos;
            if self.scope.apply(&change).is_err() {
                return Vec::new();
            }
        }
        add_token(&mut colors, &self.scope, start, end);
        colors
    }
}

fn add_token(tokens: &mut Vec<Token>, scope: &ScopeStack, start: usize, end: usize) {
    if start >= end {
        return;
    }
    let Some(ink) = ink(scope) else { return };
    let (start, end) = (start as u16, end as u16);
    if let Some(previous) = tokens.last_mut()
        && previous.end == start
        && previous.ink == ink
    {
        previous.end = end;
    } else {
        tokens.push(Token { start, end, ink });
    }
}

fn ink(scope: &ScopeStack) -> Option<Ink> {
    static RULES: OnceLock<Vec<(Scope, Ink)>> = OnceLock::new();
    let rules = RULES.get_or_init(|| {
        [
            ("comment", Ink::Comment),
            ("string", Ink::String),
            ("constant.numeric", Ink::Literal),
            ("constant.language", Ink::Literal),
            ("keyword", Ink::Keyword),
            ("storage", Ink::Keyword),
            ("entity.name.function", Ink::Name),
            ("entity.name.type", Ink::Name),
            ("support.type", Ink::Name),
        ]
        .into_iter()
        .map(|(name, ink)| (Scope::new(name).expect("syntax scope"), ink))
        .collect()
    });
    scope.as_slice().iter().rev().find_map(|scope| {
        rules
            .iter()
            .find(|(prefix, _)| prefix.is_prefix_of(*scope))
            .map(|(_, ink)| *ink)
    })
}
