//! The command line: each file read from its bytes and checked against the
//! Arlington PDF Model, and its content against ISO 32000-2, each finding
//! printed with the bytes it's at.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::mem;
use std::num::NonZero;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;

use anyhow::{Context, Result, bail};
use clap::builder::{OsStringValueParser, TypedValueParser};
use clap::error::ErrorKind;
use clap::{ArgAction, CommandFactory, Parser};
use pdf_lint::check::escaped;
use pdf_lint::{
    Allowances, Class, Exempt, Finding, Hold, Made, Model, OpenError, Options, Password, Report,
    Snippets, UnlistedIn, Version, check, file_version,
};
use serde::Serialize;
use serde_json::ser::{CharEscape, CompactFormatter, Formatter};
use zeroize::{Zeroize as _, Zeroizing};

/// What `--help` says before the usage. clap wraps nothing, so this and
/// each option's help are broken by hand, within 80 columns.
const ABOUT: &str = "\
Checks each FILE against the Arlington PDF Model, and its content against
ISO 32000-2, reading it from its bytes, and prints each finding with the
bytes it's at. It decodes object streams, cross-reference streams and
content streams, and decrypts what's encrypted, itself.";

/// What `--help` says after the options.
const EXITS: &str = "\
It exits 0 when every file is clean, 1 when there are findings, and 2
when a file can't be read or the command line is wrong.";

/// The command line as clap reads it: each option takes the next word as
/// its value, whatever it begins with, the last of one given twice wins,
/// and files go anywhere among the options.
#[derive(Parser)]
#[command(
    name = "pdf-lint",
    bin_name = "pdf-lint",
    version,
    about = ABOUT,
    after_help = EXITS,
    disable_help_flag = true,
    disable_version_flag = true,
    args_override_self = true,
    arg_required_else_help = true
)]
struct Cli {
    #[arg(
        value_name = "FILE",
        required = true,
        value_parser = path(),
        help = "a file to check; - is standard input"
    )]
    files: Vec<PathBuf>,
    #[arg(
        long,
        value_name = "FILE",
        allow_hyphen_values = true,
        value_parser = path(),
        help = "hold only the objects FILE names, a line each:\n\
                `12 0 built` or `3 0 merged`"
    )]
    hold: Option<PathBuf>,
    #[arg(
        long,
        help = "hold every object as built, so that a key the\n\
                model doesn't list is a finding\n\
                (by default, as merged)"
    )]
    built: bool,
    #[arg(
        long,
        value_name = "FILE",
        allow_hyphen_values = true,
        value_parser = path(),
        help = "keys a built object may have though the model\n\
                doesn't list them, a name a line: `/MyKey`, or\n\
                `/My*` for every key it begins"
    )]
    exempt: Option<PathBuf>,
    #[arg(
        long,
        value_name = "W",
        allow_hyphen_values = true,
        value_parser = unlisted,
        help = "which held objects a key the model doesn't list is\n\
                a finding in: built (the default), all, or never;\n\
                it's counted in any"
    )]
    unlisted: Option<UnlistedIn>,
    #[arg(
        long,
        help = "find what the version checked at deprecates: a\n\
                key, a type or a value (by default, counted only)"
    )]
    deprecations: bool,
    #[arg(
        long,
        help = "find each resource the content read never uses, as\n\
                a font or an image its resources name for nothing\n\
                (by default, counted only); not --unlisted's keys"
    )]
    unused: bool,
    #[arg(
        long,
        help = "find a linearized file's departures from Annex F\n\
                that readers get past, as its errors are\n\
                (by default, counted only)"
    )]
    departures: bool,
    #[arg(
        long,
        value_name = "E",
        allow_hyphen_values = true,
        help = "check each FILE under these extensions too,\n\
                besides those it declares: the model's names for\n\
                them, a comma between (Malforms,AAPL)"
    )]
    extensions: Option<String>,
    #[arg(
        long,
        help = "hold only the objects the newest incremental\n\
                update wrote: those it rewrote as merged, new\n\
                ones as built; and leave out what a rewritten\n\
                object, or the trailer, already had in the\n\
                revision it updates"
    )]
    last_update: bool,
    #[arg(
        long,
        value_name = "FILE",
        allow_hyphen_values = true,
        value_parser = path(),
        help = "leave out the findings FILE, the file each FILE\n\
                was written from, already had: an incremental\n\
                update of it object by object, a rewrite of it by\n\
                where each finding is, or, where FILE has nothing\n\
                there, anywhere in it"
    )]
    baseline: Option<PathBuf>,
    #[arg(
        long,
        value_name = "V",
        allow_hyphen_values = true,
        value_parser = pdf_version,
        help = "check each FILE as PDF V, 1.0 to 1.7 or 2.0, not\n\
                as the version its header and catalog give, and\n\
                what it's set against, a baseline or the revision\n\
                before an update, as V too"
    )]
    pdf_version: Option<Version>,
    #[arg(
        long,
        value_name = "DIR",
        allow_hyphen_values = true,
        value_parser = path(),
        help = "check against the tables in DIR, a checkout of the\n\
                Arlington model's tsv/latest, as they are, not the\n\
                embedded ones, whose cells that contradict\n\
                ISO 32000-2 are corrected"
    )]
    model: Option<PathBuf>,
    #[arg(
        long,
        help = "check each object as one table, as TestGrammar\n\
                does: a field and its widget merged in one\n\
                dictionary as one of the two (by default, as\n\
                both), and a key unlisted by the first table\n\
                that reaches an object though another that\n\
                does lists it"
    )]
    one_table: bool,
    #[arg(
        long,
        value_name = "TSV",
        allow_hyphen_values = true,
        value_parser = path(),
        help = "leave out the findings TSV allows: a # header,\n\
                then table, key, rule, file, version and reason,\n\
                tab apart; a version, as the file is checked as"
    )]
    allow: Option<PathBuf>,
    #[arg(
        long,
        help = "print the whole report: tables, checks not made,\n\
                keys the model doesn't list"
    )]
    full: bool,
    #[arg(
        long,
        value_name = "PW",
        allow_hyphen_values = true,
        help = "the files' password, user or owner, when it isn't\n\
                empty: tried in its SASLprep form (RFC 4013) and\n\
                as UTF-8, then in PDFDocEncoding, WinAnsiEncoding\n\
                and MacRomanEncoding; it's in the process's\n\
                arguments, which others on the machine may read:\n\
                --password-file keeps it out"
    )]
    password: Option<String>,
    #[arg(
        long,
        value_name = "FILE",
        allow_hyphen_values = true,
        value_parser = path(),
        conflicts_with = "password",
        help = "the files' password, as --password takes it, but\n\
                read from FILE's first line, its line end off, and\n\
                no further; - is standard input"
    )]
    password_file: Option<PathBuf>,
    #[arg(
        long,
        value_name = "N",
        allow_hyphen_values = true,
        value_parser = jobs,
        help = "check N files at once (by default, as many as\n\
                there are CPUs); the report is in the files' order\n\
                all the same"
    )]
    jobs: Option<NonZero<usize>>,
    #[arg(
        long,
        value_name = "F",
        allow_hyphen_values = true,
        value_parser = json_format,
        help = "text (the default), or json: a line of JSON for\n\
                each file, with its findings and the whole\n\
                report's counts"
    )]
    format: Option<bool>,
    // Stops the parse where it's met; `main` prints the version.
    #[arg(
        short = 'V',
        long,
        action = ArgAction::Version,
        help = "print the version, and the model's commit,\n\
                corrections, additions and hash"
    )]
    version: (),
    #[arg(short = 'h', long, action = ArgAction::Help, help = "print this")]
    help: (),
}

/// A path as it's given, any bytes: an empty word too, which is then a
/// file that can't be read, where clap's own parser of paths refuses it.
fn path() -> impl TypedValueParser<Value = PathBuf> {
    OsStringValueParser::new().map(PathBuf::from)
}

/// `--jobs`' number.
fn jobs(n: &str) -> Result<NonZero<usize>, &'static str> {
    n.parse().map_err(|_| "not a number above 0")
}

/// `--pdf-version`'s version, which reads no model.
fn pdf_version(v: &str) -> Result<Version, &'static str> {
    v.parse()
        .map_err(|_| "not a PDF version, 1.0 to 1.7 or 2.0")
}

/// `--unlisted`'s objects.
fn unlisted(w: &str) -> Result<UnlistedIn, &'static str> {
    UnlistedIn::named(w).ok_or("built, all or never")
}

/// `--format`'s: whether it's json, not text.
fn json_format(f: &str) -> Result<bool, &'static str> {
    match f {
        "text" => Ok(false),
        "json" => Ok(true),
        _ => Err("text or json"),
    }
}

struct Args {
    files: Vec<PathBuf>,
    hold: Option<PathBuf>,
    built: bool,
    exempt: Option<PathBuf>,
    last_update: bool,
    baseline: Option<PathBuf>,
    pdf_version: Option<Version>,
    model: Option<PathBuf>,
    /// The model the files are checked against: the embedded one, until
    /// [`run`] has loaded `--model`'s.
    tables: &'static Model,
    one_table: bool,
    unlisted: UnlistedIn,
    deprecations: bool,
    unused: bool,
    departures: bool,
    /// `--extensions` as written: the names.
    extensions: Vec<String>,
    /// The extensions it names, checked against the model's.
    named: BTreeSet<String>,
    allow: Option<PathBuf>,
    full: bool,
    /// The password `--password` gives, taken from clap's `String` as it's
    /// parsed, or `--password-file`'s, once [`run`] has read it; wiped when
    /// it's dropped.
    password: Option<Given>,
    /// `--password-file`'s file, until [`run`] reads it.
    password_file: Option<PathBuf>,
    jobs: Option<NonZero<usize>>,
    json: bool,
}

/// A password given, and the option that gave it, which a file it doesn't
/// open is said to be unread by.
struct Given {
    password: Password,
    by: By,
}

/// The option that gave a password.
#[derive(Clone, Copy)]
enum By {
    /// `--password`, in the process's arguments.
    Argument,
    /// `--password-file`, read from its file or standard input.
    File,
}

/// What every file is checked with.
struct Setup {
    args: Args,
    hold: Hold,
    exempt: Vec<Exempt>,
    allow: Option<Allowances>,
    baseline: Option<Baseline>,
    /// The model the files are checked against, as the JSON report says:
    /// its hash ([`Model::digest`]), 64 hex digits.
    model: String,
}

/// The file `--baseline` names: its bytes, and its report at each version a
/// file is checked at, as each is first asked for.
struct Baseline {
    /// Its bytes, which open: [`run`] has seen that they do.
    data: Vec<u8>,
    /// What it's checked with, as the files are, but its version.
    options: Options,
    reports: Mutex<BTreeMap<Version, Arc<Report>>>,
}

impl Baseline {
    /// Its report at `version`, every object held as merged, with the
    /// paths the walk reached.
    fn report(&self, version: Version) -> Arc<Report> {
        let mut reports = self.reports.lock().unwrap_or_else(PoisonError::into_inner);
        let report = reports.entry(version).or_insert_with(|| {
            let mut options = self.options.clone();
            options.version = Some(version);
            options.paths = true;
            let report = check(&self.data, &Hold::All(Made::Merged), &options);
            Arc::new(report.expect("the baseline opened when it was read"))
        });
        Arc::clone(report)
    }
}

/// What a file's findings are set against, to leave out what it carried.
enum Against {
    Nothing,
    /// The file it updates, object by object.
    Number(Arc<Report>),
    /// The file it rewrote, finding by finding where it is.
    Path(Arc<Report>),
}

/// What checking one file printed and found.
struct Checked {
    out: String,
    err: String,
    findings: usize,
    unread: bool,
}

fn main() -> ExitCode {
    let args = match args() {
        Ok(args) => args,
        // clap stops where `--version` is met, and its version is printed
        // here, with the model's.
        Err(e) if e.kind() == ErrorKind::DisplayVersion => {
            print(&version());
            return ExitCode::SUCCESS;
        }
        // The help, on stdout, or what's wrong with the command line, on
        // stderr; a closed pipe isn't an error either.
        Err(e) => {
            let _ = e.print();
            return ExitCode::from(if e.use_stderr() { 2 } else { 0 });
        }
    };
    match run(args) {
        Ok(code) => code,
        Err(e) => {
            // The binary writes to stderr, which no library may: what stopped
            // the run.
            #[allow(clippy::print_stderr)]
            {
                eprintln!("pdf-lint: {e:#}");
            }
            ExitCode::from(2)
        }
    }
}

/// The command line's arguments, as clap reads them and then as only this
/// can check them: an error is clap's, as are `--help` and `--version`,
/// which stop the parse where they're met. But `-h` or `-V` with more after
/// it in the same word, which clap takes for the flag, is no option.
fn args() -> Result<Args, clap::Error> {
    let cli = match Cli::try_parse() {
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            return Err(match joined(&Cli::command(), std::env::args_os()) {
                Some(word) => Cli::command().error(
                    ErrorKind::UnknownArgument,
                    format!(
                        "unexpected argument '{}' found: -h and -V each stand alone",
                        word.to_string_lossy()
                    ),
                ),
                None => e,
            });
        }
        parsed => parsed?,
    };
    let refused = |reason: &str| Cli::command().error(ErrorKind::ArgumentConflict, reason);
    let stdins = (cli.files.iter()).filter(|path| *path == Path::new("-"));
    let stdins = stdins.count();
    if stdins > 1 {
        return Err(refused("- more than once: standard input is read once"));
    }
    if stdins > 0 && cli.password_file.as_deref() == Some(Path::new("-")) {
        return Err(refused(
            "--password-file - and a FILE -: standard input is read once",
        ));
    }
    if cli.hold.is_some() && cli.built {
        return Err(refused(
            "--hold and --built: a hold file says how each object was made",
        ));
    }
    if cli.last_update && (cli.hold.is_some() || cli.built) {
        return Err(refused(
            "--last-update holds what the update wrote, with neither --hold nor --built",
        ));
    }
    let built = cli.hold.is_some() || cli.built || cli.last_update;
    let unlisted = cli.unlisted.unwrap_or(UnlistedIn::Built);
    match unlisted {
        _ if cli.exempt.is_none() => {}
        UnlistedIn::Never => {
            return Err(refused(
                "--exempt and --unlisted never: no key the model doesn't list is a finding",
            ));
        }
        UnlistedIn::Built if !built => {
            return Err(refused(
                "--exempt: a key the model doesn't list is a finding only in a built object, which takes --built, --hold or --last-update (or in any, with --unlisted all)",
            ));
        }
        UnlistedIn::Built | UnlistedIn::All => {}
    }
    if cli.last_update && cli.baseline.is_some() {
        return Err(refused(
            "--last-update and --baseline: the update's baseline is the revision before it",
        ));
    }
    let extensions = (cli.extensions.iter())
        .flat_map(|names| names.split(','))
        .map(|name| name.trim().to_string())
        .collect();
    Ok(Args {
        files: cli.files,
        hold: cli.hold,
        built: cli.built,
        exempt: cli.exempt,
        last_update: cli.last_update,
        baseline: cli.baseline,
        pdf_version: cli.pdf_version,
        model: cli.model,
        tables: Model::embedded(),
        one_table: cli.one_table,
        unlisted,
        deprecations: cli.deprecations,
        unused: cli.unused,
        departures: cli.departures,
        extensions,
        named: BTreeSet::new(),
        allow: cli.allow,
        full: cli.full,
        password: cli.password.map(|password| Given {
            password: Password::new(password),
            by: By::Argument,
        }),
        password_file: cli.password_file,
        jobs: cli.jobs,
        json: cli.format.unwrap_or(false),
    })
}

/// The word that stopped clap at `--help` or `--version`, when it's `-h` or
/// `-V` with more after it, as `-hold` is: clap acts on the flag as soon as
/// it reads it, before what follows in the same word, and so would print
/// the help and exit 0. As `command` reads `words` (the program's name,
/// then its arguments), it's the first word that's neither an option's
/// value nor a file, as any other short word is an error before it.
fn joined(command: &clap::Command, words: impl IntoIterator<Item = OsString>) -> Option<OsString> {
    let mut words = words.into_iter().skip(1);
    while let Some(word) = words.next() {
        let bytes = word.as_encoded_bytes();
        if bytes == b"--" {
            return None;
        }
        if let Some(long) = bytes.strip_prefix(b"--") {
            if long == b"help" || long == b"version" {
                return None;
            }
            // Its value is the next word, whatever it begins with, but
            // after an `=` it's this one's.
            let valued = command.get_arguments().any(|arg| {
                arg.get_long().is_some_and(|name| name.as_bytes() == long)
                    && arg.get_action().takes_values()
            });
            if valued {
                words.next();
            }
        } else if bytes.len() > 1 && bytes[0] == b'-' {
            return (bytes.len() > 2).then_some(word);
        }
    }
    None
}

/// What `--version` prints: pdf-lint's version, then the embedded model's
/// commit, its corrections and additions, and its hash.
fn version() -> String {
    let hash = Model::embedded().digest();
    let (n, m) = (Model::corrections(), Model::additions());
    format!(
        "pdf-lint {}\nArlington PDF Model {}, {n} cells corrected and {m} rows added (sha256 {hash})\n",
        env!("CARGO_PKG_VERSION"),
        Model::COMMIT
    )
}

/// `text` on stdout, as much as is read of it: no one reading any more,
/// as when it's piped to `head`, isn't an error.
fn print(text: &str) {
    let _ = io::stdout().lock().write_all(text.as_bytes());
}

fn run(mut args: Args) -> Result<ExitCode> {
    // First: an allowance's table, an extension's name and every check
    // read it.
    if let Some(dir) = &args.model {
        args.tables = Model::load(dir).with_context(|| format!("--model {}", dir.display()))?;
    }
    if !args.extensions.is_empty() {
        let model = args.tables.extensions();
        // Each is a claim about the file, so there's no naming them all:
        // no file is PDF/A-3, PDF/VT-2 and PDF/X at once.
        if let Some(name) = args.extensions.iter().find(|name| !model.contains(*name)) {
            let model: Vec<&str> = model.iter().map(String::as_str).collect();
            bail!(
                "--extensions: {name:?} isn't an extension the model names, which are {}",
                model.join(", ")
            );
        }
        args.named = args.extensions.iter().cloned().collect();
    }
    // Before any file the password opens is read.
    if let Some(path) = args.password_file.take() {
        let password =
            password_file(&path).with_context(|| format!("--password-file {}", path.display()))?;
        args.password = Some(Given {
            password,
            by: By::File,
        });
    }
    let hold = match &args.hold {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            Hold::parse(&text).with_context(|| path.display().to_string())?
        }
        None if args.built => Hold::All(Made::Built),
        None => Hold::All(Made::Merged),
    };
    let exempt = match &args.exempt {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            Exempt::parse(&text).with_context(|| path.display().to_string())?
        }
        None => Vec::new(),
    };
    let allow = (args.allow.as_deref())
        .map(|path| Allowances::read(path, args.tables))
        .transpose()?;
    let baseline = match &args.baseline {
        Some(path) => {
            let data =
                std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            let options = against(&args, None);
            // Whether it opens, said now and not at the first file set
            // against it.
            if let Err(error) = file_version(&data, &options) {
                bail!("--baseline {}: {}", path.display(), why(error, &args));
            }
            let reports = Mutex::new(BTreeMap::new());
            Some(Baseline {
                data,
                options,
                reports,
            })
        }
        None => None,
    };
    let model = args.tables.digest().to_string();
    let setup = Setup {
        args,
        hold,
        exempt,
        allow,
        baseline,
        model,
    };
    let (mut findings, mut unread) = (0, false);
    let mut stdout = io::stdout().lock();
    checked_in_order(&setup, |checked| {
        // The binary writes to stderr, which no library may: what checking
        // the file said there.
        #[allow(clippy::print_stderr)]
        {
            eprint!("{}", checked.err);
        }
        findings += checked.findings;
        unread |= checked.unread;
        // Stopped when no one reads the report any more, as when it's
        // piped to `head`.
        stdout.write_all(checked.out.as_bytes()).is_ok()
    });
    if let Some(allow) = &setup.allow {
        for unused in allow.unused() {
            let line = unused.line;
            // The binary writes to stderr, which no library may: an allowance
            // that allowed nothing.
            #[allow(clippy::print_stderr)]
            {
                eprintln!("note: the allowance on line {line} allowed nothing");
            }
        }
    }
    Ok(match (unread, findings) {
        (true, _) => ExitCode::from(2),
        (false, 0) => ExitCode::SUCCESS,
        (false, _) => ExitCode::from(1),
    })
}

/// Each file checked, on `--jobs` threads (by default, as many as there are
/// CPUs, or one where that can't be told), and handed to `report` in the
/// order the files were given, as [`in_order`] says.
fn checked_in_order(setup: &Setup, report: impl FnMut(Checked) -> bool) {
    let jobs = (setup.args.jobs)
        .or_else(|| thread::available_parallelism().ok())
        .map_or(1, NonZero::get);
    in_order(&setup.args.files, jobs, |path| checked(path, setup), report);
}

/// The file at `path` checked. A panic is a bug, but it's one file's: it's
/// said which, and the rest are checked.
fn checked(path: &Path, setup: &Setup) -> Checked {
    panic::catch_unwind(AssertUnwindSafe(|| check_file(path, setup))).unwrap_or_else(|_| {
        let why = "pdf-lint panicked checking it";
        unread(path, why, setup.args.json, &setup.model)
    })
}

/// Each of `files` checked by `check`, on as many as `jobs` threads, and
/// handed to `report` in the order of `files`, each as soon as those before
/// it are, until `report` says to stop. With one job, or one file, they're
/// checked in turn on the calling thread, none spawned, each handed to
/// `report` before the next is checked: so a target without threads (WASI's
/// wasip1, whose one job is the default) checks them, and a stop checks no
/// more.
fn in_order<T: Send>(
    files: &[PathBuf],
    jobs: usize,
    check: impl Fn(&Path) -> T + Sync,
    mut report: impl FnMut(T) -> bool,
) {
    let jobs = jobs.min(files.len());
    if jobs <= 1 {
        for path in files {
            if !report(check(path)) {
                break;
            }
        }
        return;
    }
    let next = AtomicUsize::new(0);
    let (send, receive) = mpsc::channel();
    thread::scope(|scope| {
        for _ in 0..jobs {
            let (send, next, check) = (send.clone(), &next, &check);
            scope.spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = files.get(i) else { break };
                    if send.send((i, check(path))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(send);
        // Files checked ahead of their turn wait here.
        let mut early = BTreeMap::new();
        let mut due = 0;
        'files: for (i, checked) in receive {
            early.insert(i, checked);
            while let Some(checked) = early.remove(&due) {
                if !report(checked) {
                    // The workers stop as they find no one to send to.
                    break 'files;
                }
                due += 1;
            }
        }
    });
}

/// Why a file isn't checked, as the command line says it: one that's
/// encrypted and that no password `args` give opens, though it encrypts
/// its strings or streams, by the option that gave the password, as
/// what's in its object streams would be missing, its content unread, and
/// its strings ciphertext; and one with no incremental update, by the
/// option that asked for its newest alone.
fn why(error: OpenError, args: &Args) -> String {
    let by = args.password.as_ref().map(|given| given.by);
    match (&error, by) {
        (OpenError::Locked { .. }, None) => {
            "it needs a password: give it with --password-file or --password".to_string()
        }
        (OpenError::Locked { .. }, Some(By::Argument)) => {
            "the password --password gives doesn't open it".to_string()
        }
        (OpenError::Locked { .. }, Some(By::File)) => {
            "the password --password-file gives doesn't open it".to_string()
        }
        (OpenError::NoUpdate, _) => format!("--last-update: {error}"),
        // An error the library has come to give since: in its own words.
        (error, _) => error.to_string(),
    }
}

/// The most bytes `--password-file`'s first line may hold before its LF:
/// far more than a password is (pdf-crypt takes 127 bytes of one at most),
/// and so a file or a device that never ends a line is read no further.
const PASSWORD_BYTES: usize = 64 * 1024;

/// `--password-file`'s password: the first line of the file at `path`, or
/// of standard input for `-`, its line end, LF or CR LF, off.
fn password_file(path: &Path) -> Result<Password> {
    let file = match path == Path::new("-") {
        true => stdin_file(),
        false => File::open(path),
    };
    first_line(file?)
}

/// Standard input as a file of its own, over a duplicate of its descriptor,
/// so that what's read of it goes straight to the caller's buffer and not
/// through std's `Stdin`, whose buffer would keep a copy for the process's
/// life.
#[cfg(unix)]
fn stdin_file() -> io::Result<File> {
    use std::os::fd::AsFd as _;
    io::stdin().as_fd().try_clone_to_owned().map(File::from)
}

/// Standard input as a file of its own, over a duplicate of its handle,
/// so that what's read of it goes straight to the caller's buffer and not
/// through std's `Stdin`, whose buffer would keep a copy for the process's
/// life.
#[cfg(windows)]
fn stdin_file() -> io::Result<File> {
    use std::os::windows::io::AsHandle as _;
    io::stdin().as_handle().try_clone_to_owned().map(File::from)
}

/// Where standard input has no descriptor or handle to duplicate, it isn't
/// read for a password.
#[cfg(not(any(unix, windows)))]
fn stdin_file() -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "standard input isn't read as a file here",
    ))
}

/// The first line `file` gives, its line end, LF or CR LF, off: the whole
/// of it where no line ends. It's read unbuffered, straight into room made
/// for [`PASSWORD_BYTES`] and one more up front, a chunk at a time, until
/// a line end, the end, or past that many, which is refused: so a
/// terminal's Enter ends it, nothing past the chunk that holds the line
/// end is read, and nothing moves the password and leaves a copy behind.
/// What's read past the line is wiped at once, the rest when it's dropped,
/// and so are the bytes of a line that isn't UTF-8.
fn first_line(mut file: File) -> Result<Password> {
    let mut room = Zeroizing::new(vec![0; PASSWORD_BYTES + 1]);
    let mut filled = 0;
    let line = loop {
        if filled == room.len() {
            bail!("its first line is longer than 64 KiB");
        }
        let n = match file.read(&mut room[filled..]) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        let start = filled;
        filled += n;
        match room[start..filled].iter().position(|&b| b == b'\n') {
            // Its CR off too, which may be the chunk before's last byte.
            Some(lf) => {
                let end = start + lf;
                break end - usize::from(end > 0 && room[end - 1] == b'\r');
            }
            None if n == 0 => break filled,
            None => {}
        }
    };
    room[line..filled].zeroize();
    room.truncate(line);
    match String::from_utf8(mem::take(&mut *room)) {
        Ok(password) => Ok(Password::new(password)),
        Err(e) => {
            drop(Zeroizing::new(e.into_bytes()));
            bail!("its first line isn't UTF-8")
        }
    }
}

/// One file read and checked, with what's to print about it.
fn check_file(path: &Path, setup: &Setup) -> Checked {
    let Setup {
        args,
        hold,
        exempt,
        allow,
        baseline,
        model,
    } = setup;
    let name = path.display().to_string();
    let stdin = path == Path::new("-");
    let data = match stdin {
        true => {
            let mut data = Vec::new();
            io::stdin().lock().read_to_end(&mut data).map(|_| data)
        }
        false => std::fs::read(path),
    };
    let data = match data {
        Ok(data) => data,
        Err(e) => return unread(path, &e.to_string(), args.json, model),
    };
    // The file's own check, at --pdf-version's version, else its own;
    // or, with --last-update, its newest update's, set against the
    // revision before it, which the library checks too.
    let mut options = against(args, args.pdf_version);
    options.exempt = exempt.clone();
    options.last_update = args.last_update;
    let mut report = match check(&data, hold, &options) {
        Ok(report) => report,
        Err(error) => return unread(path, &why(error, args), args.json, model),
    };
    let version = report.version;
    // What it's checked as. What it's set against is checked as that too,
    // as a version moves findings, and held as merged, so that only the
    // file's findings take its exempt keys.
    let checked_as = args.pdf_version.unwrap_or(version);
    let against = match (report.before.take(), baseline) {
        (Some(before), _) => Against::Number(Arc::new(*before)),
        // An incremental update of the baseline begins with its bytes.
        (None, Some(b)) if data.starts_with(&b.data) => Against::Number(b.report(checked_as)),
        (None, Some(b)) => Against::Path(b.report(checked_as)),
        (None, None) => Against::Nothing,
    };
    let kept = match &against {
        Against::Nothing => report.findings.iter().collect(),
        Against::Number(before) => report.since(before),
        Against::Path(baseline) => report.by_path(baseline),
    };
    let carried = report.findings.len() - kept.len();
    let shown: Vec<_> = (kept.iter().copied())
        .filter(|f| (allow.as_ref()).is_none_or(|a| a.allows(f, checked_as, Some(&name)).is_none()))
        .collect();
    let allowed = kept.len() - shown.len();
    if args.json {
        let line = json(
            &name,
            version,
            checked_as,
            args.one_table,
            args.unlisted,
            args.deprecations,
            args.unused,
            args.departures,
            model,
            &report,
            &shown,
            allowed,
            carried,
        );
        return match line {
            Ok(out) => Checked {
                out,
                err: String::new(),
                findings: shown.len(),
                unread: false,
            },
            Err(e) => unread(path, &format!("{e:#}"), true, model),
        };
    }
    let objects = report.objects();
    let left_out = |n, what| match n {
        0 => String::new(),
        n => format!(", {n} {what}"),
    };
    let allowed = left_out(carried, "carried") + &left_out(allowed, "allowed");
    let checked_as = match checked_as == version {
        true => String::new(),
        false => format!(", checked as {checked_as}"),
    };
    // The file's name escaped, as a finding's line is: a folder's names
    // are anyone's.
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{}: PDF {version}{checked_as}, {objects} objects checked, {} findings{allowed}",
        escaped(&name),
        shown.len()
    );
    if args.full {
        for line in report.to_string().lines().filter(|l| !l.starts_with("- ")) {
            let _ = writeln!(out, "  {line}");
        }
    }
    // Each finding's bytes under its line, where it has them.
    let mut snippets = Snippets::new(&data, &options);
    for finding in &shown {
        let _ = writeln!(out, "- {finding}");
        if let Some(line) = snippets.line(finding) {
            let _ = writeln!(out, "    | {line}");
        }
    }
    Checked {
        out,
        err: String::new(),
        findings: shown.len(),
        unread: false,
    }
}

/// What a file, and what it's set against, are checked with, as the
/// command line says, at `version`: how many tables an object is checked
/// as, which objects a key the model doesn't list is a finding in,
/// whether deprecations, unused resources and a linearization's departures
/// are findings, and the extensions it's checked under besides those it
/// declares; against the model `--model` names, else the embedded one, and
/// opened by the password given.
fn against(args: &Args, version: Option<Version>) -> Options {
    let mut options = Options::default();
    options.model = args.tables;
    options.passwords = (args.password.iter())
        .map(|given| given.password.clone())
        .collect();
    options.version = version;
    options.one_table = args.one_table;
    options.unlisted = args.unlisted;
    options.deprecations = args.deprecations;
    options.unused = args.unused;
    options.departures = args.departures;
    options.extensions = args.named.clone();
    options
}

/// A file that couldn't be read or checked, and why: said on standard
/// error, escaped as a report's lines are, and in the JSON report too, as
/// it is, with the version of pdf-lint and the model's hash, as every line
/// has them.
fn unread(path: &Path, why: &str, json: bool, model: &str) -> Checked {
    let name = path.display().to_string();
    let mut err = format!("{}: {}\n", escaped(&name), escaped(why));
    let out = match json {
        true => {
            let unread = Unread {
                pdf_lint: env!("CARGO_PKG_VERSION"),
                model,
                file: &name,
                error: why,
            };
            // It can't fail, as `line` says; if it did, that's said too.
            line(&unread).unwrap_or_else(|e| {
                let _ = writeln!(err, "{}: {}", escaped(&name), escaped(&format!("{e:#}")));
                String::new()
            })
        }
        false => String::new(),
    };
    Checked {
        out,
        err,
        findings: 0,
        unread: true,
    }
}

/// One file's report as a line of JSON, a [`Line`].
#[allow(clippy::too_many_arguments)]
fn json(
    name: &str,
    version: Version,
    checked_as: Version,
    one_table: bool,
    unlisted: UnlistedIn,
    deprecations: bool,
    unused: bool,
    departures: bool,
    model: &str,
    report: &Report,
    shown: &[&Finding],
    allowed: usize,
    carried: usize,
) -> Result<String> {
    line(&Line {
        pdf_lint: env!("CARGO_PKG_VERSION"),
        file: name,
        version: version.to_string(),
        checked_as: checked_as.to_string(),
        one_table,
        unlisted_in: unlisted.name(),
        deprecations,
        unused_findings: unused,
        departure_findings: departures,
        extensions: &report.extensions,
        model,
        objects: report.objects(),
        keys: report.keys,
        findings: (shown.iter())
            .map(|f| Found {
                rule: f.rule.name(),
                code: f.code.as_str(),
                table: &f.table,
                key: &f.key,
                path: &f.path,
                object: f.object.map(|id| (id.number, id.generation)),
                made: f.made.name(),
                value: &f.value,
                at: f.at.map(|at| At {
                    stream: at.stream().map(|id| (id.number, id.generation)),
                    start: at.start(),
                    end: at.end(),
                }),
            })
            .collect(),
        carried,
        allowed,
        tables: &report.checked,
        not_checked: (report.unchecked.iter())
            .map(|(u, &count)| NotChecked {
                column: u.column,
                why: &u.why,
                table: &u.table,
                key: &u.key,
                count,
            })
            .collect(),
        unlisted: (report.unlisted.iter())
            .map(|(u, &count)| {
                let (class, extension) = match &u.class {
                    Class::Second => ("second", None),
                    Class::Third => ("third", None),
                    Class::Other => ("other", None),
                    Class::Extension(name) => ("extension", Some(name.as_str())),
                };
                Unlisted {
                    table: &u.table,
                    key: &u.key,
                    class,
                    extension,
                    count,
                }
            })
            .collect(),
        deprecated: (report.deprecated.iter())
            .map(|((table, key), &count)| Count { table, key, count })
            .collect(),
        content_read: report.content,
        linearized: report.linearized.map(|l| l.name()),
        unused: (report.unused.iter())
            .map(|((table, key), &count)| Count { table, key, count })
            .collect(),
        departures: (report.departures.iter())
            .map(|((table, key), &count)| Count { table, key, count })
            .collect(),
        ignored: (report.ignored.iter())
            .map(|((table, key), &count)| Count { table, key, count })
            .collect(),
        no_table: report.no_table,
        ties: report.ties,
        truncated: report.truncated,
        two_contexts: report.two_contexts,
        two_tables: report.two_tables,
    })
}

/// One file's report, as a line of JSON: the version of pdf-lint that
/// wrote it, the file's version, the version it was checked as, whether as
/// one table an object (`--one-table`), which held objects a key the model
/// doesn't list is a finding in (`--unlisted`), whether deprecations are
/// findings (`--deprecations`), whether unused resources are
/// (`--unused`), whether a linearization's departures are
/// (`--departures`), the extensions it was checked under, and the model's
/// hash, `model`; its findings, each with where its bytes are;
/// how many were left out as carried and as allowed; and the counts
/// `--full` prints. The fields are in the order the line has them.
#[derive(Serialize)]
struct Line<'a> {
    pdf_lint: &'a str,
    /// The file as the text report names it, a byte that isn't UTF-8 as
    /// U+FFFD; not a `Path`, which serde writes only when it's UTF-8.
    file: &'a str,
    version: String,
    checked_as: String,
    one_table: bool,
    unlisted_in: &'a str,
    deprecations: bool,
    unused_findings: bool,
    departure_findings: bool,
    extensions: &'a BTreeSet<String>,
    model: &'a str,
    objects: usize,
    keys: usize,
    findings: Vec<Found<'a>>,
    carried: usize,
    allowed: usize,
    /// How many objects were checked as each table, by its name.
    tables: &'a BTreeMap<String, usize>,
    not_checked: Vec<NotChecked<'a>>,
    unlisted: Vec<Unlisted<'a>>,
    deprecated: Vec<Count<'a>>,
    /// How many units of content were read: a page's streams as one, a
    /// form's, a pattern's or a glyph's alone.
    content_read: usize,
    /// Whether the file is linearized, and whether that holds: `holds`,
    /// `fails`, `updated` or `not-taken`, null where it doesn't say it's
    /// linearized.
    linearized: Option<&'a str>,
    /// Resources nothing in the content read uses, by table and key.
    unused: Vec<Count<'a>>,
    /// A linearization's departures from Annex F, by table and key.
    departures: Vec<Count<'a>>,
    ignored: Vec<Count<'a>>,
    no_table: usize,
    ties: usize,
    truncated: usize,
    two_contexts: usize,
    two_tables: usize,
}

/// A finding, with where its bytes are; its object is `[n,g]`, or null
/// for a table's trailer. Its code is its rule's name, or that, `/` and
/// the kind of fault it says.
#[derive(Serialize)]
struct Found<'a> {
    rule: &'a str,
    code: &'a str,
    table: &'a str,
    key: &'a str,
    path: &'a str,
    object: Option<(u32, u16)>,
    made: &'a str,
    value: &'a str,
    at: Option<At>,
}

/// Where a finding's bytes are: in the file, or in the decoded data of the
/// stream `stream`, `[n,g]`, an object stream or a content stream.
#[derive(Serialize)]
struct At {
    stream: Option<(u32, u16)>,
    start: usize,
    end: usize,
}

/// A key the model doesn't list, and how many times: `extension` names the
/// extension when that's its class, and isn't written otherwise.
#[derive(Serialize)]
struct Unlisted<'a> {
    table: &'a str,
    key: &'a str,
    class: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    extension: Option<&'a str>,
    count: usize,
}

/// A key, by table, and how many times: one deprecated, an unused
/// resource's category, a linearization's departures, or one ignored.
#[derive(Serialize)]
struct Count<'a> {
    table: &'a str,
    key: &'a str,
    count: usize,
}

/// A check not made, why, where, and how many times.
#[derive(Serialize)]
struct NotChecked<'a> {
    column: &'a str,
    why: &'a str,
    table: &'a str,
    key: &'a str,
    count: usize,
}

/// The line of a file that couldn't be read or checked.
#[derive(Serialize)]
struct Unread<'a> {
    pdf_lint: &'a str,
    model: &'a str,
    file: &'a str,
    error: &'a str,
}

/// `value` as a line of JSON, written by [`Reports`]. Into a `Vec`, and
/// with strings alone for keys, it can't fail.
fn line(value: &impl Serialize) -> Result<String> {
    let mut out = Vec::new();
    let mut json = serde_json::Serializer::with_formatter(&mut out, Reports);
    value.serialize(&mut json)?;
    out.push(b'\n');
    Ok(String::from_utf8(out)?)
}

/// How the reports are written: serde_json's compact JSON, but for
/// backspace and form feed, which serde_json writes `\b` and `\f`. Here
/// they're `\u0008` and `\u000c`, as every other character below U+0020
/// is but tab, line feed and carriage return, in lowercase (RFC 8259, 7,
/// allows either), so that a report is the bytes it's always been.
struct Reports;

impl Formatter for Reports {
    fn write_char_escape<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        escape: CharEscape,
    ) -> io::Result<()> {
        match escape {
            CharEscape::Backspace => writer.write_all(b"\\u0008"),
            CharEscape::FormFeed => writer.write_all(b"\\u000c"),
            escape => CompactFormatter.write_char_escape(writer, escape),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::thread::{self, ThreadId};

    use super::in_order;

    /// Files named `0` to `n - 1`.
    fn files(n: usize) -> Vec<PathBuf> {
        (0..n).map(|i| PathBuf::from(i.to_string())).collect()
    }

    /// `n` files through [`in_order`] with `jobs`, `report` saying to stop
    /// once it's been handed `stop` of them: each file checked, with the
    /// thread it was checked on, and those handed to `report`.
    fn run(n: usize, jobs: usize, stop: usize) -> (Vec<(PathBuf, ThreadId)>, Vec<PathBuf>) {
        let checked = Mutex::new(Vec::new());
        let mut reported = Vec::new();
        let check = |path: &Path| {
            let on = thread::current().id();
            checked.lock().unwrap().push((path.to_owned(), on));
            path.to_owned()
        };
        in_order(&files(n), jobs, check, |path| {
            reported.push(path);
            reported.len() < stop
        });
        (checked.into_inner().unwrap(), reported)
    }

    /// One job checks each file on the calling thread and spawns none, so
    /// a target without threads checks them: each is handed on before the
    /// next is checked, so a stop checks no more.
    #[test]
    fn one_job_checks_on_the_calling_thread() {
        let caller = thread::current().id();
        let on_caller = |n| {
            files(n)
                .into_iter()
                .map(|f| (f, caller))
                .collect::<Vec<_>>()
        };
        assert_eq!(run(5, 1, usize::MAX), (on_caller(5), files(5)));
        assert_eq!(run(5, 1, 2), (on_caller(2), files(2)));
        // One file is one job, whatever the jobs asked.
        assert_eq!(run(1, 8, usize::MAX), (on_caller(1), files(1)));
    }

    /// More jobs than one check on threads of their own, and the files are
    /// handed on in their order all the same, until a stop.
    #[test]
    fn jobs_check_on_threads_in_the_files_order() {
        let caller = thread::current().id();
        let (checked, reported) = run(64, 4, usize::MAX);
        assert_eq!(reported, files(64));
        assert_eq!(checked.len(), 64);
        assert!(checked.iter().all(|(_, on)| *on != caller));
        let (_, reported) = run(64, 4, 3);
        assert_eq!(reported, files(3));
    }
}
