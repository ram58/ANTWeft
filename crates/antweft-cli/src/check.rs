//! `antweft check`: show every export Antweft finds, its types, and anything skipped and why.

use crate::report::Report;
use antweft_build::BuildError;
use antweft_build::toolchain::{self, CCompiler};
use antweft_core::project::{self, Note};
use antweft_core::{Definition, Lang, Module};
use serde::Serialize;
use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Serialize)]
pub(crate) struct Pending {
    pub path: PathBuf,
    pub module: String,
    lang: Lang,
    pub reason: String,
}

#[derive(Serialize)]
pub(crate) struct ParseError {
    pub path: PathBuf,
    lang: Lang,
    line: usize,
    column: usize,
    message: String,
    /// The compiler's own output, e.g. a C preprocessor error, shown before the summary.
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<String>,
    /// What to do, when the error knows better than "fix the error above" (e.g. pkg-config's).
    #[serde(skip)]
    next: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Output {
    root: PathBuf,
    pub modules: Vec<Module>,
    pub pending: Vec<Pending>,
    pub notes: Vec<Note>,
    pub errors: Vec<ParseError>,
    /// Python functions native code calls by name (`@antweft.export`).
    pub exports: Vec<antweft_core::exports::PyExport>,
}

pub fn run(path: &Path, json: bool) -> ExitCode {
    // `antweft check main.py` scans the folder main.py is in.
    let root = if path.is_file() {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    } else {
        path
    };
    if !root.is_dir() {
        eprintln!(
            "{}",
            Report {
                what: format!("there's no folder at `{}`", project::display(path)),
                location: "antweft check".into(),
                next:
                    "pass the folder that holds your .py, .rs and .c files, or run it from inside that folder"
                        .into(),
            }
        );
        return ExitCode::FAILURE;
    }
    let out = match scan(root, &|| toolchain::c_compiler(None).map(|(cc, _)| cc)) {
        Ok(out) => out,
        Err(report) => {
            eprintln!("{report}");
            return ExitCode::FAILURE;
        }
    };

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&out).expect("check output serializes")
        );
    } else {
        print_human(&out);
    }
    for e in &out.errors {
        print_parse_error(e);
    }
    if out.errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Find and scan every source file under `root`. `cc` finds the C compiler, which C files need
/// for preprocessing; it's only called when there are C files.
pub(crate) fn scan(root: &Path, cc: &dyn Fn() -> Result<CCompiler, BuildError>) -> Result<Output, Report> {
    let found = project::discover(root).map_err(|e| Report {
        what: format!("couldn't read the folder: {e}"),
        location: project::display(root),
        next: "check that the folder exists and you can read it".into(),
    })?;
    let exports = antweft_core::exports::scan(root).map_err(|e| Report {
        what: e.message,
        location: format!("{}:{}", project::display(&e.file), e.line),
        next: "fix the function, or remove `@antweft.export` from it".into(),
    })?;
    let mut out = Output {
        root: root.to_path_buf(),
        modules: Vec::new(),
        pending: Vec::new(),
        notes: found.notes,
        errors: Vec::new(),
        exports,
    };
    let compiler: OnceCell<Result<CCompiler, BuildError>> = OnceCell::new();
    for file in found.files {
        let error = |line, column, message: String, details| ParseError {
            path: file.path.clone(),
            lang: file.lang,
            line,
            column,
            message,
            details,
            next: None,
        };
        let source = match std::fs::read_to_string(root.join(&file.path)) {
            Ok(s) => s,
            Err(e) => {
                out.errors
                    .push(error(0, 0, format!("couldn't read the file: {e}"), None));
                continue;
            }
        };
        match file.lang {
            Lang::Rust => match antweft_scan_rust::scan(&file.module, &file.path, &source) {
                Ok(mut m) => {
                    m.cargo = file.cargo.clone();
                    out.modules.push(m);
                }
                Err(e) => out.errors.push(error(e.line, e.column, e.message, None)),
            },
            Lang::Go => {
                // A cgo file: its preamble's C types, for `//export` functions written with them
                // . Without a C compiler, those functions are skipped.
                let preamble = if antweft_build::go::uses_cgo(&source) {
                    compiler
                        .get_or_init(cc)
                        .as_ref()
                        .ok()
                        .and_then(|cc| cgo_preamble_c(root, &file.path, &file.module, &source, cc))
                } else {
                    None
                };
                let long = antweft_build::long_bits();
                let lookup = |name: &str| {
                    preamble
                        .as_deref()
                        .and_then(|pre| antweft_scan_c::c_type_named(pre, name, long))
                };
                // A module folder: its root package is every .go file there, scanned together so a
                // type's methods and constructor may be in any of them.
                if let Some(g) = &file.go_mod {
                    match scan_go_package(root, &file.module, &g.dir, &file.path, &lookup) {
                        Ok(mut m) => {
                            m.go_mod = Some(g.clone());
                            if m.go_package.as_deref() == Some("main") {
                                out.notes.push(project::Note {
                                    path: g.dir.clone(),
                                    message: "is a Go `package main` module, which can't be imported; make its root \
                                              package a library"
                                        .into(),
                                });
                                continue;
                            }
                            out.modules.push(m);
                        }
                        Err(e) => out.errors.push(e),
                    }
                    continue;
                }
                match antweft_scan_go::scan_with(&file.module, &file.path, &source, &lookup) {
                    Ok(m) => out.modules.push(m),
                    Err(e) => out.errors.push(error(e.line, e.column, e.message, None)),
                }
            }
            Lang::C => {
                let cc = match compiler.get_or_init(cc) {
                    Ok(cc) => cc,
                    Err(e) => {
                        out.pending.push(Pending {
                            path: file.path.clone(),
                            module: file.module.clone(),
                            lang: Lang::C,
                            reason: format!("needs a C compiler to scan: {}; {}", e.what, e.next),
                        });
                        continue;
                    }
                };
                if file.c_lib.is_some() {
                    match scan_c_lib(root, &file, cc) {
                        Ok(m) => out.modules.push(m),
                        Err(e) => out.errors.push(ParseError {
                            next: Some(e.next),
                            ..error(0, 0, e.what, e.details)
                        }),
                    }
                    continue;
                }
                if antweft_build::is_cpp(&file.path) {
                    match scan_cpp(root, &file.path, &file.module, cc) {
                        Ok(Some(m)) => out.modules.push(m),
                        Ok(None) => out.notes.push(Note {
                            path: file.path.clone(),
                            message: format!(
                                "is C++ with no header next to it, so Antweft can't see its API; add `{}` \
                                 declaring the functions Python calls inside `extern \"C\"`",
                                project::display(&file.path.with_extension("hpp"))
                            ),
                        }),
                        Err(e) => out.errors.push(ParseError {
                            next: Some(e.next),
                            ..error(0, 0, e.what, e.details)
                        }),
                    }
                    continue;
                }
                match scan_c(root, &file.path, &file.module, &source, cc) {
                    Ok(m) => out.modules.push(m),
                    Err(e) => out.errors.push(ParseError {
                        next: Some(e.next),
                        ..error(0, 0, e.what, e.details)
                    }),
                }
            }
        }
    }
    apply_function_settings(&mut out.modules)?;
    if out.exports.is_empty() {
        antweft_core::release_gil_for_kept_callbacks(&mut out.modules);
    } else {
        // Native code may call the exported Python functions from its own threads.
        antweft_core::release_gil_everywhere(&mut out.modules);
    }
    Ok(out)
}

/// `[functions]` in antweft.toml: a GIL choice or `skip` for named functions. A name that
/// matches nothing is an error, so a typo doesn't pass silently.
fn apply_function_settings(modules: &mut [antweft_core::Module]) -> Result<(), Report> {
    let config = antweft_core::config::current();
    for (key, setting) in &config.functions {
        let (module, function) = key.split_once('.').expect("checked when read");
        let found = modules.iter_mut().find(|m| m.name == module).and_then(|m| {
            if let Some(i) = m.functions.iter().position(|f| f.name == function) {
                Some((m, Some(i)))
            } else if m.skipped.iter().any(|s| s.name == function) {
                Some((m, None)) // already skipped: nothing to do
            } else {
                None
            }
        });
        let Some((m, index)) = found else {
            return Err(Report {
                what: format!("antweft.toml sets `{key}`, but there's no such function"),
                location: project::display(&config.root.join(antweft_core::config::FILE)),
                next: "check the module and function names; `antweft check` lists them".into(),
            });
        };
        let Some(i) = index else { continue };
        if setting.skip {
            let f = m.functions.remove(i);
            m.skipped.push(antweft_core::Skipped {
                name: f.name,
                file: f.file,
                line: f.line,
                reason: "skipped in antweft.toml".into(),
                hint: None,
            });
        } else if let Some(gil) = setting.gil {
            m.functions[i].mark_gil(gil.mark());
        }
    }
    Ok(())
}

/// A cgo file's preamble, preprocessed with its own folder on the include path; `None` if it
/// can't be (the build then reports the C error against the file).
fn cgo_preamble_c(
    root: &Path,
    path: &Path,
    module: &str,
    source: &str,
    cc: &antweft_build::toolchain::CCompiler,
) -> Option<String> {
    let dir = root.join(".antweft").join("build");
    std::fs::create_dir_all(&dir).ok()?;
    let file = dir.join(format!("{module}.cgo-preamble.c"));
    std::fs::write(&file, antweft_build::go::cgo_preamble(source)).ok()?;
    let user_dir = root.join(path).parent()?.to_path_buf();
    let shims = antweft_build::c_shims(root).ok()?;
    antweft_build::preprocess_with(cc, root, &file, &[&user_dir, &shims], &[]).ok()
}

/// A C++ file's module: the `extern "C"` API its header declares, read
/// as C (C++ forms of the C headers come from Antweft's stand-ins), plus an honest skip for each
/// C++ class. `None` when there's no header.
fn scan_cpp(root: &Path, path: &Path, module: &str, cc: &CCompiler) -> Result<Option<Module>, BuildError> {
    let Some(header) = antweft_build::cpp_header(root, path) else {
        return Ok(None);
    };
    let sys = antweft_build::syslibs::for_file(root, path)?;
    scan_header(root, path, &header, module, module, &[], &sys.compile, cc, true).map(Some)
}

/// A C or C++ library folder: the API of every header under its `include/`, as one module.
fn scan_c_lib(root: &Path, file: &project::SourceFile, cc: &CCompiler) -> Result<Module, BuildError> {
    let lib = file.c_lib.as_ref().expect("a library");
    let sys = antweft_build::syslibs::for_files(root, &lib.sources)?;
    let includes: Vec<PathBuf> = lib.include_dirs.iter().map(|d| root.join(d)).collect();
    let includes: Vec<&Path> = includes.iter().map(PathBuf::as_path).collect();
    let mut merged: Option<Module> = None;
    for (i, header) in lib.api.iter().enumerate() {
        let tag = format!("{}.{i}", file.module);
        let m = scan_header(
            root,
            &file.path,
            header,
            &file.module,
            &tag,
            &includes,
            &sys.compile,
            cc,
            antweft_build::cpp::free_functions_cross(root, &lib.sources, header),
        )?;
        match &mut merged {
            None => merged = Some(m),
            Some(all) => {
                all.functions.extend(m.functions);
                all.skipped.extend(m.skipped);
                all.classes.extend(m.classes);
            }
        }
    }
    let mut m = merged.expect("a library has headers");
    m.c_lib = file.c_lib.clone();
    Ok(m)
}

/// One header's API: its C declarations (C++ blanked out) and its C++ classes. `tag` names the
/// generated files; `includes` are folders on the include path besides the header's own.
#[allow(clippy::too_many_arguments)]
fn scan_header(
    root: &Path,
    path: &Path,
    header: &Path,
    module: &str,
    tag: &str,
    includes: &[&Path],
    sys_compile: &[String],
    cc: &CCompiler,
    free: bool,
) -> Result<Module, BuildError> {
    let header = header.to_path_buf();
    let shims = antweft_build::c_shims(root)?;
    let original = std::fs::read_to_string(root.join(&header)).unwrap_or_default();
    // C reads a view of the header with its C++ blanked out, lines kept where they were; the
    // header's own folder stays on the include path for its quoted includes.
    let view = antweft_build::cpp::c_view_of(&original, free);
    let build_dir = root.join(".antweft").join("build");
    std::fs::create_dir_all(&build_dir).map_err(|e| BuildError::io(e, &build_dir))?;
    let view_path = build_dir.join(format!("{tag}.cview.h"));
    std::fs::write(&view_path, &view).map_err(|e| BuildError::io(e, &view_path))?;
    let view_rel = view_path.strip_prefix(root).unwrap_or(&view_path).to_path_buf();
    let header_dir = root
        .join(&header)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root.to_path_buf());
    let mut dirs: Vec<&Path> = vec![&shims, &header_dir];
    dirs.extend_from_slice(includes);
    let pp = antweft_build::preprocess_with(cc, root, &view_rel, &dirs, sys_compile)?;
    let own = antweft_scan_c::own_lines(&pp, |marker| antweft_build::same_file(root, marker, &view_rel));
    let api = antweft_scan_c::CFile {
        own: &own,
        original: &view,
    };
    let mut m = antweft_scan_c::scan_api(module, path, &api, antweft_build::long_bits());
    for f in &mut m.functions {
        f.file = Some(header.clone());
    }
    for s in &mut m.skipped {
        s.file = Some(header.clone());
    }
    for c in &mut m.classes {
        c.file = Some(header.clone());
    }
    // C++ classes: generated `extern "C"` functions over each, scanned as a C object.
    let classes = antweft_build::cpp::classes_of(&original, free);
    for k in &classes {
        for (member, line, why) in &k.skipped {
            m.skipped.push(antweft_core::Skipped {
                name: if k.is_free() {
                    member.clone()
                } else if *member == k.name {
                    k.name.clone()
                } else {
                    format!("{}.{member}", k.name)
                },
                file: Some(header.clone()),
                line: *line,
                reason: why.clone(),
                hint: None,
            });
        }
        // (A class template without `instantiate` already says so.)
        let template = k
            .skipped
            .iter()
            .any(|(_, _, why)| why.starts_with("a class template"));
        if k.constructor.is_none() && !template && !k.is_free() {
            let abstract_class = k.skipped.iter().any(|(_, _, why)| why.contains("pure virtual"));
            m.skipped.push(antweft_core::Skipped {
                name: k.name.clone(),
                file: Some(header.clone()),
                line: k.line,
                reason: if abstract_class {
                    format!(
                        "`{}` is abstract (it has pure virtual functions); classes deriving from it cross",
                        k.name
                    )
                } else {
                    format!(
                        "`{}` has no public constructor Python can call (with C-typed parameters)",
                        k.name
                    )
                },
                hint: (!abstract_class).then(|| {
                    "add a public constructor taking numbers, bool, strings, vectors or pointers".into()
                }),
            });
        }
    }
    if antweft_build::cpp::needs_wrappers(&classes) {
        let generated = antweft_build::cpp::c_header(&project::display(&header), &classes);
        let gen_path = root
            .join(".antweft")
            .join("build")
            .join(format!("{tag}.classes.h"));
        if let Some(d) = gen_path.parent() {
            std::fs::create_dir_all(d).map_err(|e| BuildError::io(e, d))?;
        }
        std::fs::write(&gen_path, &generated).map_err(|e| BuildError::io(e, &gen_path))?;
        let rel = gen_path.strip_prefix(root).unwrap_or(&gen_path).to_path_buf();
        let pp = antweft_build::preprocess_with(cc, root, &rel, includes, sys_compile)?;
        let own = antweft_scan_c::own_lines(&pp, |marker| antweft_build::same_file(root, marker, &rel));
        let api = antweft_scan_c::CFile {
            own: &own,
            original: &generated,
        };
        let extra = antweft_scan_c::scan_api(module, path, &api, antweft_build::long_bits());
        // Each class and method keeps the header's file and line.
        for mut c in extra.classes {
            let Some(k) = classes.iter().find(|k| k.name == c.name) else {
                continue;
            };
            c.file = Some(header.clone());
            c.line = k.line;
            if let Some(ctor) = &mut c.constructor {
                ctor.file = Some(header.clone());
                ctor.line = k.constructor.as_ref().map_or(k.line, |x| x.line);
            }
            let line_of = |name: &str| {
                k.methods
                    .iter()
                    .find(|cm| cm.name == name)
                    .map_or(k.line, |cm| cm.line)
            };
            for x in &mut c.methods {
                x.function.file = Some(header.clone());
                x.function.line = line_of(&x.function.name);
            }
            for f in &mut c.statics {
                f.file = Some(header.clone());
                f.line = line_of(&f.name);
            }
            m.classes.push(c);
        }
        // Free C++ functions: their wrappers, under their own names (the scanner renames them).
        if let Some(free) = classes.iter().find(|k| k.is_free()) {
            for mut f in extra.functions {
                f.file = Some(header.clone());
                f.line = free
                    .methods
                    .iter()
                    .find(|x| x.name == f.name)
                    .map_or(f.line, |x| x.line);
                m.functions.push(f);
            }
        }
        for mut sk in extra.skipped {
            sk.file = Some(header.clone());
            m.skipped.push(sk);
        }
    }
    Ok(m)
}

/// Preprocess a C file (and its `.h`, if there's one next to it) and scan it.
fn scan_c(
    root: &Path,
    path: &Path,
    module: &str,
    source: &str,
    cc: &CCompiler,
) -> Result<Module, BuildError> {
    let own = |rel: &Path| -> Result<String, BuildError> {
        let pp = antweft_build::preprocess(cc, root, rel)?;
        Ok(antweft_scan_c::own_lines(&pp, |marker| {
            antweft_build::same_file(root, marker, rel)
        }))
    };
    let c_own = own(path)?;
    let header_path = path.with_extension("h");
    let header = if root.join(&header_path).is_file() {
        let original = std::fs::read_to_string(root.join(&header_path)).unwrap_or_default();
        Some((own(&header_path)?, original))
    } else {
        None
    };
    let c = antweft_scan_c::CFile {
        own: &c_own,
        original: source,
    };
    let h = header
        .as_ref()
        .map(|(own, original)| antweft_scan_c::CFile { own, original });
    Ok(antweft_scan_c::scan(
        module,
        path,
        &c,
        h.as_ref(),
        antweft_build::long_bits(),
    ))
}

/// Report a file that couldn't be scanned: the compiler's output first, then the summary.
pub(crate) fn print_parse_error(e: &ParseError) {
    if let Some(d) = &e.details {
        eprintln!("{}\n", d.trim_end());
    }
    eprintln!("{}", parse_error_report(e));
}

fn parse_error_report(e: &ParseError) -> Report {
    let file = project::display(&e.path);
    match e.lang {
        // An Antweft marker with a bad value isn't a Rust syntax error: say what to write.
        Lang::Rust if e.message.starts_with("`antweft: ") => Report {
            what: format!("`{file}`: {}", e.message),
            location: format!("{file}:{}:{}", e.line, e.column),
            next: "fix that comment, or remove it to use Antweft's default".into(),
        },
        Lang::Rust => Report {
            what: format!("`{file}` isn't valid Rust: {}", e.message),
            location: format!("{file}:{}:{}", e.line, e.column),
            next: "fix the syntax there; `antweft run` will show the Rust compiler's full explanation".into(),
        },
        Lang::C => Report {
            what: e.message.clone(),
            location: file,
            next: e.next.clone().unwrap_or_else(|| {
                "fix the error shown above (often a missing #include), then run this again".into()
            }),
        },
        Lang::Go => Report {
            what: format!("`{file}` isn't valid Go: {}", e.message),
            location: format!("{file}:{}:{}", e.line, e.column),
            next: "fix the syntax there; `antweft run` will show the Go compiler's full explanation".into(),
        },
    }
}

fn print_human(out: &Output) {
    let total = out.modules.len() + out.pending.len() + out.errors.len();
    for e in &out.exports {
        println!(
            "{}:{} → native code can call {} (@antweft.export)",
            project::display(&e.file),
            e.line,
            e.signature()
        );
    }
    if total == 0 && out.notes.is_empty() {
        println!("No .rs or .c files found in {}.", project::display(&out.root));
        println!("Put a Rust or C file next to your Python code, e.g. fast.rs, then run this again.");
        return;
    }

    let width = out
        .modules
        .iter()
        .flat_map(|m| &m.functions)
        .map(|f| f.python_signature().chars().count())
        .max()
        .unwrap_or(0)
        .min(70);

    for m in &out.modules {
        match &m.c_lib {
            Some(l) => println!(
                "{}/ (library: {} sources, {} headers) → import {}",
                project::display(&l.dir),
                l.sources.len(),
                l.api.len(),
                m.name
            ),
            None => println!("{} → import {}", project::display(&m.path), m.name),
        }
        if m.functions.is_empty() && m.skipped.is_empty() && m.classes.is_empty() {
            match m.lang {
                Lang::Rust => println!("  (no `pub fn` found; only top-level `pub fn` items are exported)"),
                Lang::C => println!("  (no functions found; `static` functions aren't exported)"),
                Lang::Go => println!(
                    "  (no exported functions found; Go exports names that start with a capital letter)"
                ),
            }
        }
        for f in &m.functions {
            match antweft_gen::not_built_yet(f) {
                None => println!("  ✓ {:<width$}   {}", f.python_signature(), f.gil_text()),
                Some(why) => {
                    println!("  · {:<width$}   not built yet", f.python_signature());
                    println!("      {why}");
                }
            }
            for w in &f.warnings {
                println!("      warning ({}:{}): {w}", m.where_is(f.file.as_ref()), f.line);
            }
        }
        // Classes: the constructor's signature, then each method and static function.
        for c in &m.classes {
            let init = c.constructor.as_ref().map_or_else(
                || "  (made by functions; no constructor)".to_string(),
                |f| {
                    f.python_signature()
                        .replacen(&format!("{}(", f.name), "(", 1)
                        .split(" -> ")
                        .next()
                        .unwrap_or("")
                        .to_string()
                },
            );
            println!(
                "  class {}{init}   ({}:{})",
                c.name,
                m.where_is(c.file.as_ref()),
                c.line
            );
            let rows = c
                .statics
                .iter()
                .map(|f| (format!("static {}", f.python_signature()), f))
                .chain(c.methods.iter().map(|me| {
                    let how = if me.receiver == antweft_core::Receiver::Mut {
                        "changes it"
                    } else {
                        "reads it"
                    };
                    (
                        format!("{} ({how})", me.function.python_signature()),
                        &me.function,
                    )
                }));
            for (shown, f) in rows {
                match antweft_gen::not_built_yet(f) {
                    None => println!("    ✓ {shown}   {}", f.gil_text()),
                    Some(why) => println!("    · {shown}   not built yet: {why}"),
                }
            }
        }
        for d in m.definitions() {
            let file = project::display(&m.path);
            match d {
                Definition::Record(r) => {
                    let fields: Vec<String> = r
                        .fields
                        .iter()
                        .map(|f| {
                            let opt = if r.union { " | None" } else { "" };
                            format!("{}: {}{opt}", f.name, f.ty.python())
                        })
                        .collect();
                    let kind = if r.union { "union" } else { "record" };
                    println!("  {kind} {}({})   ({file}:{})", r.name, fields.join(", "), r.line);
                }
                Definition::Enum(e) => {
                    let values: Vec<String> = e
                        .variants
                        .iter()
                        .map(|v| format!("{} = {}", v.name, v.value))
                        .collect();
                    println!("  enum {}: {}   ({file}:{})", e.name, values.join(", "), e.line);
                }
            }
        }
        for s in &m.skipped {
            println!(
                "  ✗ {}   skipped ({}:{})",
                s.name,
                m.where_is(s.file.as_ref()),
                s.line
            );
            println!("      {}", s.reason);
            if let Some(h) = &s.hint {
                println!("      hint: {h}");
            }
        }
        println!();
    }
    for p in &out.pending {
        println!("{} → import {}", project::display(&p.path), p.module);
        println!("  · {}", p.reason);
        println!();
    }
    for e in &out.errors {
        println!("{} → not scanned", project::display(&e.path));
        match e.lang {
            Lang::Rust => println!("  ✗ isn't valid Rust (line {}); see the error below", e.line),
            Lang::C => println!("  ✗ couldn't be preprocessed; see the error below"),
            Lang::Go => println!("  ✗ isn't valid Go (line {}); see the error below", e.line),
        }
        println!();
    }
    if !out.notes.is_empty() {
        println!("Notes");
        for n in &out.notes {
            let path = project::display(&n.path);
            let path = if path.is_empty() { ".".to_string() } else { path };
            println!("  {path}: {}", n.message);
        }
        println!();
    }

    let later: usize = out
        .modules
        .iter()
        .flat_map(|m| &m.functions)
        .filter(|f| antweft_gen::not_built_yet(f).is_some())
        .count();
    let ready: usize = out.modules.iter().map(|m| m.functions.len()).sum::<usize>() - later;
    let skipped: usize = out.modules.iter().map(|m| m.skipped.len()).sum();
    let count = |lang| out.modules.iter().filter(|m| m.lang == lang).count();
    let (rust, c, go) = (count(Lang::Rust), count(Lang::C), count(Lang::Go));
    let mut parts = Vec::new();
    if rust > 0 || (c == 0 && go == 0) {
        parts.push(format!("{rust} {}", plural(rust, "Rust module", "Rust modules")));
    }
    if c > 0 {
        parts.push(format!("{c} {}", plural(c, "C module", "C modules")));
    }
    if go > 0 {
        parts.push(format!("{go} {}", plural(go, "Go module", "Go modules")));
    }
    let mut summary = format!(
        "{}, {ready} {} ready, {skipped} skipped",
        parts.join(", "),
        plural(ready, "function", "functions"),
    );
    let classes: usize = out.modules.iter().map(|m| m.classes.len()).sum();
    if classes > 0 {
        summary += &format!(" · {classes} {}", plural(classes, "class", "classes"));
    }
    if later > 0 {
        summary += &format!(" · {later} not built yet");
    }
    if !out.pending.is_empty() {
        summary += &format!(
            " · {} {} not scanned",
            out.pending.len(),
            plural(out.pending.len(), "C file", "C files")
        );
    }
    if !out.errors.is_empty() {
        summary += &format!(
            " · {} {} couldn't be parsed",
            out.errors.len(),
            plural(out.errors.len(), "file", "files")
        );
    }
    println!("{summary}");
}

fn plural<'a>(n: usize, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 { one } else { many }
}

/// A Go module folder's root package: every non-test `.go` file in `dir`, scanned as one text
/// (Go's grammar takes several `package` and `import` clauses), so a type's methods may be in
/// any file. Lines are mapped back to their own files.
fn scan_go_package(
    root: &Path,
    module: &str,
    dir: &Path,
    first: &Path,
    lookup: antweft_scan_go::CTypeLookup,
) -> Result<antweft_core::Module, ParseError> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(root.join(dir))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".go") && !n.ends_with("_test.go"))
                .map(|n| dir.join(n))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let package_of = |text: &str| {
        text.lines()
            .map(str::trim)
            .find_map(|l| l.strip_prefix("package "))
            .map(|p| p.split_whitespace().next().unwrap_or("").to_string())
    };
    let err = |path: &Path, line: usize, column: usize, message: String| ParseError {
        path: path.to_path_buf(),
        lang: Lang::Go,
        line,
        column,
        message,
        details: None,
        next: None,
    };
    let mut combined = String::new();
    // (first line in `combined`, file)
    let mut spans: Vec<(usize, PathBuf)> = Vec::new();
    let mut package: Option<(String, PathBuf)> = None;
    for rel in &files {
        let text = std::fs::read_to_string(root.join(rel))
            .map_err(|e| err(rel, 0, 0, format!("couldn't read the file: {e}")))?;
        let p = package_of(&text).unwrap_or_default();
        match &package {
            None => package = Some((p, rel.clone())),
            Some((q, other)) if *q != p => {
                return Err(err(
                    rel,
                    1,
                    1,
                    format!(
                        "`{}` is package `{p}`, but `{}` is package `{q}`; a module folder's files are one package",
                        project::display(rel),
                        project::display(other)
                    ),
                ));
            }
            Some(_) => {}
        }
        spans.push((combined.lines().count() + 1, rel.clone()));
        combined.push_str(&text);
        if !text.ends_with('\n') {
            combined.push('\n');
        }
    }
    let locate = |line: usize| -> (PathBuf, usize) {
        spans
            .iter()
            .rev()
            .find(|(start, _)| line >= *start)
            .map_or((first.to_path_buf(), line), |(start, f)| {
                (f.clone(), line - start + 1)
            })
    };
    let mut m = antweft_scan_go::scan_with(module, first, &combined, lookup).map_err(|e| {
        let (f, l) = locate(e.line);
        err(&f, l, e.column, e.message)
    })?;
    let fix = |file: &mut Option<PathBuf>, line: &mut usize| {
        let (f, l) = locate(*line);
        *file = Some(f);
        *line = l;
    };
    for f in &mut m.functions {
        fix(&mut f.file, &mut f.line);
    }
    for c in &mut m.classes {
        fix(&mut c.file, &mut c.line);
        for x in c
            .methods
            .iter_mut()
            .map(|x| &mut x.function)
            .chain(c.constructor.iter_mut())
            .chain(c.statics.iter_mut())
        {
            fix(&mut x.file, &mut x.line);
        }
    }
    for sk in &mut m.skipped {
        fix(&mut sk.file, &mut sk.line);
    }
    Ok(m)
}
