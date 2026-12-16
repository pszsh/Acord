#![feature(rustc_private)]

extern crate rustc_codegen_ssa;
extern crate rustc_driver;
extern crate rustc_hir;
extern crate rustc_interface;
extern crate rustc_middle;
extern crate rustc_session;
extern crate rustc_span;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use rustc_middle::mono::{CodegenUnit, MonoItem, MonoItemPartitions};
use rustc_hir::def::DefKind;
use rustc_middle::ty::{GenericArgKind, GenericArgs, TyCtxt, TyKind};
use rustc_span::def_id::DefId;
use rustc_middle::util::Providers;
use rustc_span::source_map::{FileLoader, RealFileLoader};

const COMPILE: u32 = 1;
const CHECK: u32 = 2;
const PATCH: u32 = 3;
const SERVE: &str = "--serve";
const CALLS: &str = "SPORE_CALLS";
const UNHELD: [&str; 4] = [CALLS, "CARGO_MAKEFLAGS", "MAKEFLAGS", "MFLAGS"];
const PATCH_UNIT: &str = "spore_patch";
const SPORE_FLAGS: [&str; 2] = ["-Zcross-crate-inline-threshold=never", "-Clto=off"];

struct Call {
    args: Vec<String>,
    cwd: PathBuf,
    env: Vec<(String, String)>,
}

struct Request {
    kind: u32,
    call: Call,
    buffers: BTreeMap<PathBuf, String>,
    patched: Vec<Range<usize>>,
}

fn read_u32(input: &mut impl Read) -> Option<u32> {
    let mut bytes = [0; 4];
    match input.read_exact(&mut bytes) {
        Ok(()) => Some(u32::from_le_bytes(bytes)),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => None,
        Err(e) => panic!("spore's driver could not read its request: {e}"),
    }
}

fn read_count(input: &mut impl Read) -> usize {
    read_u32(input).expect("a request is never cut short") as usize
}

fn read_text(input: &mut impl Read) -> String {
    let mut bytes = vec![0; read_count(input)];
    input.read_exact(&mut bytes).expect("a request is never cut short");
    String::from_utf8(bytes).expect("a request's text is UTF-8")
}

fn read_texts(input: &mut impl Read) -> Vec<String> {
    (0..read_count(input)).map(|_| read_text(input)).collect()
}

fn read_call(input: &mut impl Read) -> Call {
    let args = read_texts(input);
    let cwd = PathBuf::from(read_text(input));
    let env = (0..read_count(input)).map(|_| (read_text(input), read_text(input))).collect();
    Call { args, cwd, env }
}

fn read_request(kind: u32, input: &mut impl Read) -> Request {
    let call = read_call(input);
    let buffers = (0..read_count(input)).map(|_| (PathBuf::from(read_text(input)), read_text(input))).collect();
    let patched = (0..read_count(input)).map(|_| read_count(input)..read_count(input)).collect();
    Request { kind, call, buffers, patched }
}

fn write_u32(output: &mut Vec<u8>, value: u32) {
    output.extend_from_slice(&value.to_le_bytes());
}

fn write_text(output: &mut Vec<u8>, text: &str) {
    write_u32(output, text.len() as u32);
    output.extend_from_slice(text.as_bytes());
}

fn write_texts<'a>(output: &mut Vec<u8>, texts: impl ExactSizeIterator<Item = &'a str>) {
    write_u32(output, texts.len() as u32);
    for text in texts {
        write_text(output, text);
    }
}

fn written_call(call: &Call) -> Vec<u8> {
    let mut output = Vec::new();
    write_texts(&mut output, call.args.iter().map(String::as_str));
    write_text(&mut output, &call.cwd.display().to_string());
    write_u32(&mut output, call.env.len() as u32);
    for (key, value) in &call.env {
        write_text(&mut output, key);
        write_text(&mut output, value);
    }
    output
}

fn absolute(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| std::path::absolute(path).expect("the working directory exists"))
}

type Files = Arc<Mutex<BTreeMap<PathBuf, String>>>;

struct Held {
    files: Files,
    read: Arc<Mutex<Vec<PathBuf>>>,
}

impl FileLoader for Held {
    fn file_exists(&self, path: &Path) -> bool {
        self.files.lock().expect("the files are never poisoned").contains_key(&absolute(path)) || RealFileLoader.file_exists(path)
    }

    fn read_file(&self, path: &Path) -> io::Result<String> {
        let path = absolute(path);
        self.read.lock().expect("the read list is never poisoned").push(path.clone());
        let mut files = self.files.lock().expect("the files are never poisoned");
        if let Some(text) = files.get(&path) {
            return Ok(text.clone());
        }
        let text = RealFileLoader.read_file(&path)?;
        files.insert(path, text.clone());
        Ok(text)
    }

    fn read_binary_file(&self, path: &Path) -> io::Result<Arc<[u8]>> {
        RealFileLoader.read_binary_file(path)
    }

    fn current_directory(&self) -> io::Result<PathBuf> {
        RealFileLoader.current_directory()
    }
}

type Partition = for<'tcx> fn(TyCtxt<'tcx>, ()) -> MonoItemPartitions<'tcx>;

static FULL_PARTITION: OnceLock<Partition> = OnceLock::new();
#[derive(Clone)]
struct Places {
    file: PathBuf,
    ranges: Vec<Range<usize>>,
}

static PATCHED: Mutex<Option<Places>> = Mutex::new(None);

fn patched_places() -> Option<Places> {
    PATCHED.lock().expect("the patched places are never poisoned").clone()
}

struct Matching<'p> {
    file: &'p Path,
    ranges: &'p [Range<usize>],
    files: RefCell<HashMap<String, bool>>,
}

impl<'p> Matching<'p> {
    fn new(file: &'p Path, ranges: &'p [Range<usize>]) -> Matching<'p> {
        Matching { file, ranges, files: RefCell::new(HashMap::new()) }
    }

    fn is_file(&self, name: String) -> bool {
        *self.files.borrow_mut().entry(name).or_insert_with_key(|name| absolute(Path::new(name)) == self.file)
    }

    fn is_edited(&self, tcx: TyCtxt<'_>, id: DefId) -> bool {
        let Some(local) = id.as_local() else { return false };
        if !matches!(tcx.def_kind(id), DefKind::Fn | DefKind::AssocFn) {
            return false;
        }
        let span = tcx.source_span(local);
        let map = tcx.sess.source_map();
        let (lo, hi) = (map.lookup_byte_offset(span.lo()), map.lookup_byte_offset(span.hi()));
        if !self.is_file(lo.sf.name.prefer_local_unconditionally().to_string()) {
            return false;
        }
        let (start, end) = (lo.pos.0 as usize, hi.pos.0 as usize);
        self.ranges.iter().any(|range| start < range.end && range.start < end)
    }

    fn is_within(&self, tcx: TyCtxt<'_>, id: DefId) -> bool {
        std::iter::successors(Some(id), |id| tcx.opt_parent(*id)).any(|id| self.is_edited(tcx, id))
    }

    fn carries<'tcx>(&self, tcx: TyCtxt<'tcx>, args: GenericArgs<'tcx>) -> bool {
        args.iter().flat_map(|arg| arg.walk()).any(|arg| match arg.kind() {
            GenericArgKind::Type(ty) => match ty.kind() {
                TyKind::Closure(id, _) | TyKind::CoroutineClosure(id, _) | TyKind::Coroutine(id, _) | TyKind::FnDef(id, _) => self.is_within(tcx, *id),
                _ => false,
            },
            _ => false,
        })
    }

    fn is_patched<'tcx>(&self, tcx: TyCtxt<'tcx>, item: &MonoItem<'tcx>) -> bool {
        match item {
            MonoItem::Fn(instance) => self.is_within(tcx, instance.def_id()) || self.carries(tcx, instance.args),
            _ => false,
        }
    }
}

fn patch_unit<'tcx>(tcx: TyCtxt<'tcx>, full: &MonoItemPartitions<'tcx>, matching: &Matching<'_>) -> CodegenUnit<'tcx> {
    let mut unit = CodegenUnit::new(rustc_span::Symbol::intern(PATCH_UNIT));
    for home in full.codegen_units.iter().filter(|home| home.items().keys().any(|item| matching.is_patched(tcx, item))) {
        for (item, data) in home.items() {
            if matches!(item, MonoItem::Fn(_)) {
                unit.items_mut().insert(*item, *data);
            }
        }
    }
    unit.compute_size_estimate();
    unit
}

fn partitioned<'tcx>(tcx: TyCtxt<'tcx>, (): ()) -> MonoItemPartitions<'tcx> {
    let full = FULL_PARTITION.get().expect("the full partition provider is kept")(tcx, ());
    let Some(places) = patched_places() else { return full };
    let unit = patch_unit(tcx, &full, &Matching::new(&places.file, &places.ranges));
    MonoItemPartitions { codegen_units: tcx.arena.alloc_from_iter([unit]), all_mono_items: full.all_mono_items }
}

fn providers(_session: &rustc_session::Session, providers: &mut Providers) {
    let _ = FULL_PARTITION.set(providers.queries.collect_and_partition_mono_items);
    providers.queries.collect_and_partition_mono_items = partitioned;
}

struct Compile {
    files: Files,
    read: Arc<Mutex<Vec<PathBuf>>>,
    kind: u32,
    objects: Vec<PathBuf>,
    missing: Vec<String>,
}

impl Compile {
    fn new(files: Files, read: Arc<Mutex<Vec<PathBuf>>>, kind: u32) -> Compile {
        Compile { files, read, kind, objects: Vec::new(), missing: Vec::new() }
    }

    fn patched<'tcx>(&mut self, compiler: &rustc_interface::interface::Compiler, tcx: TyCtxt<'tcx>) {
        let places = patched_places().expect("a patch request names its places");
        let unit = &tcx.collect_and_partition_mono_items(()).codegen_units[0];
        self.missing = places
            .ranges
            .iter()
            .filter(|range| {
                let matching = Matching::new(&places.file, std::slice::from_ref(range));
                !unit.items().keys().any(|item| matching.is_patched(tcx, item))
            })
            .map(|range| format!("{}:{}..{}", places.file.display(), range.start, range.end))
            .collect();
        if !self.missing.is_empty() {
            return;
        }
        let backend = &compiler.codegen_backend;
        let ongoing = backend.codegen_crate(tcx);
        let info = rustc_codegen_ssa::CrateInfo::new(tcx, backend.target_cpu(tcx.sess));
        let (results, _) = backend.join_codegen(ongoing, tcx.sess, tcx.incr_comp_session, tcx.output_filenames(()), &info);
        self.objects = results.modules.into_iter().filter_map(|module| module.object).collect();
    }
}

impl rustc_driver::Callbacks for Compile {
    fn config(&mut self, config: &mut rustc_interface::interface::Config) {
        config.file_loader = Some(Box::new(Held { files: self.files.clone(), read: self.read.clone() }));
        config.opts.trimmed_def_paths = true;
        config.override_queries = Some(providers);
    }

    fn after_analysis<'tcx>(
        &mut self,
        compiler: &rustc_interface::interface::Compiler,
        tcx: TyCtxt<'tcx>,
    ) -> rustc_driver::Compilation {
        match self.kind {
            COMPILE => rustc_driver::Compilation::Continue,
            CHECK => rustc_driver::Compilation::Stop,
            _ => {
                self.patched(compiler, tcx);
                rustc_driver::Compilation::Stop
            }
        }
    }
}

struct Environment {
    set: Vec<String>,
}

impl Environment {
    fn enter(&mut self, call: &Call) {
        for key in self.set.drain(..) {
            unsafe { std::env::remove_var(key) };
        }
        for (key, value) in &call.env {
            unsafe { std::env::set_var(key, value) };
            self.set.push(key.clone());
        }
        std::env::set_current_dir(&call.cwd)
            .unwrap_or_else(|e| panic!("spore's driver could not enter {}: {e}", call.cwd.display()));
    }
}

fn rustc_args(args: &[String]) -> Vec<String> {
    std::iter::once("rustc".to_string()).chain(args.iter().cloned()).collect()
}

fn served(request: Request, environment: &mut Environment, files: &Files) -> Vec<u8> {
    environment.enter(&request.call);
    *PATCHED.lock().expect("the patched places are never poisoned") = match request.kind {
        PATCH => {
            let [file] = request.buffers.keys().collect::<Vec<_>>()[..] else { panic!("a patch request carries exactly one file") };
            Some(Places { file: absolute(file), ranges: request.patched })
        }
        _ => None,
    };
    files.lock().expect("the files are never poisoned").extend(request.buffers);
    let read = Arc::new(Mutex::new(Vec::new()));
    let mut callbacks = Compile::new(files.clone(), read.clone(), request.kind);
    let exit = rustc_driver::catch_with_exit_code(|| rustc_driver::compiler_entrypoint(&rustc_args(&request.call.args), &mut callbacks));
    *PATCHED.lock().expect("the patched places are never poisoned") = None;
    let mut reply = Vec::new();
    write_u32(&mut reply, u32::from(exit != std::process::ExitCode::SUCCESS));
    let read = read.lock().expect("the read list is never poisoned");
    let read: Vec<String> = read.iter().map(|path| path.display().to_string()).collect();
    write_texts(&mut reply, read.iter().map(String::as_str));
    let objects: Vec<String> = callbacks.objects.iter().map(|path| path.display().to_string()).collect();
    write_texts(&mut reply, objects.iter().map(String::as_str));
    write_texts(&mut reply, callbacks.missing.iter().map(String::as_str));
    reply
}

fn serve() {
    let mut input = BufReader::new(io::stdin());
    let mut environment = Environment { set: Vec::new() };
    let files: Files = Arc::new(Mutex::new(BTreeMap::new()));
    while let Some(kind) = read_u32(&mut input) {
        assert!(matches!(kind, COMPILE | CHECK | PATCH), "spore's driver knows three requests, and was sent {kind}");
        let reply = served(read_request(kind, &mut input), &mut environment, &files);
        let mut output = io::stdout().lock();
        output.write_all(&reply).expect("spore is listening");
        output.flush().expect("spore is listening");
    }
}

fn argument<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2).find(|pair| pair[0] == flag).map(|pair| pair[1].as_str())
}

fn call_key(args: &[String]) -> Option<String> {
    let name = argument(args, "--crate-name")?;
    if name.starts_with("build_script_") {
        return None;
    }
    let kind = match args.windows(2).any(|pair| pair[0] == "--crate-type" && pair[1] == "bin") {
        true => "bin",
        false => "lib",
    };
    Some(format!("{name}-{kind}"))
}

fn recorded(calls: &Path, key: &str, call: &Call) {
    std::fs::create_dir_all(calls).unwrap_or_else(|e| panic!("spore could not make {}: {e}", calls.display()));
    let path = calls.join(key);
    let staged = calls.join(format!("{key}.{}", std::process::id()));
    std::fs::write(&staged, written_call(call)).unwrap_or_else(|e| panic!("spore could not write {}: {e}", staged.display()));
    std::fs::rename(&staged, &path).unwrap_or_else(|e| panic!("spore could not write {}: {e}", path.display()));
}

fn wrapped(mut args: Vec<String>) -> std::process::ExitCode {
    let key = call_key(&args);
    if key.is_some() {
        args.extend(SPORE_FLAGS.map(str::to_owned));
    }
    if let (Some(key), Some(calls)) = (&key, std::env::var_os(CALLS)) {
        let call = Call {
            args: args.clone(),
            cwd: std::env::current_dir().expect("cargo runs rustc in a folder that exists"),
            env: std::env::vars().filter(|(key, _)| !UNHELD.contains(&key.as_str())).collect(),
        };
        recorded(Path::new(&calls), key, &call);
    }
    let mut callbacks = Compile::new(Arc::new(Mutex::new(BTreeMap::new())), Arc::new(Mutex::new(Vec::new())), COMPILE);
    rustc_driver::catch_with_exit_code(|| rustc_driver::compiler_entrypoint(&rustc_args(&args), &mut callbacks))
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some(SERVE) => {
            serve();
            std::process::ExitCode::SUCCESS
        }
        Some(_) => wrapped(args[1..].to_vec()),
        None => panic!("spore's driver runs as cargo's workspace wrapper or with {SERVE}"),
    }
}
