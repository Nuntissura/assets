//! Command-line surface as a pure function: arguments in, (exit code, stdout text) out. The
//! example binary only forwards process arguments and prints the result, so every command is
//! testable without spawning a process, opening a window or touching the environment.
//!
//! [`run_process`] is the process entry of both binaries: [`run_streams`] with the process's diagnostics
//! around it. [`run_streams`] adds the process's stdin and stdout for the `command --stdin` session
//! (module `drive`, feature `viewer`). [`window_args`] classifies the
//! desktop binary's arguments: only no argument or an existing file opens a window.
//!
//! Refusals that keep a green exit honest (tests: `verify_checks_something_and_save_never_clobbers_the_input`
//! in `tests/harness_headless.rs`, `tests/multi_process_save.rs`): `verify` with no expectation is a usage error (exit 2);
//! `edit --save OUT` where OUT is the input PACKAGE is a usage error unless `--overwrite` and `--expect-revision` are
//! given; a `--save` over another existing file is `destination_exists` unless `--overwrite` is given (`save_package`).
#![deny(clippy::arithmetic_side_effects)]

use crate::harness::{Harness, HarnessError, References, Selection};
use crate::manual::{COMMANDS, manual_json, manual_text};
use hsk_studio_harness_core::diag_sink::{self, DiagSink};
use hsk_studio_accord::{ActorContext, ClientSessionId, TransientCorrelation};
use hsk_studio_harness_core::document_new::{self, DocumentProfile, NewDocument};
use hsk_studio_harness_core::{RunContext, asset_local_test_context};
use hsk_studio_accord::CancellationToken;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(feature = "viewer")]
mod drive;
#[cfg(feature = "viewer")]
mod drive_viewer;

pub struct CliOutput {
    pub exit: i32,
    pub stdout: String,
}

/// What the arguments of the desktop binary ask for (lane SMB-HARNESS-DRIVE-1, HBR-QUIET-002).
pub enum WindowArgs {
    /// A CLI command: [`run_process`] answers it and no window opens.
    Cli,
    /// The window, the only case that opens one.
    Window { cpu: bool, recent: Option<PathBuf>, file: Option<PathBuf> },
    /// Not understood: print this and exit; no window.
    Usage(CliOutput),
}

/// Classifies the desktop binary's arguments. A command word of the manual (first argument only, and
/// it wins over a file of that name) goes to the CLI. The window opens for no argument, for its own
/// flags alone and for `[--cpu] [--recent LIST] FILE` where FILE exists; an unknown flag, an unknown
/// word or a missing file is usage (`is_file` is the caller's file check).
pub fn window_args(args: &[String], is_file: &dyn Fn(&Path) -> bool) -> WindowArgs {
    const WINDOW: &str = "the window takes [--cpu] [--recent LIST] [FILE]";
    if args.first().is_some_and(|first| matches!(first.as_str(), "--help" | "-h") || crate::manual::COMMANDS.iter().any(|c| c.name == first.as_str())) {
        return WindowArgs::Cli;
    }
    let (mut cpu, mut recent, mut file) = (false, None, None);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--cpu" => cpu = true,
            "--recent" => match rest.next() {
                Some(path) => recent = Some(PathBuf::from(path)),
                None => return WindowArgs::Usage(usage(&format!("--recent needs a file path; {WINDOW}"))),
            },
            flag if flag.starts_with('-') => return WindowArgs::Usage(usage(&format!("unknown flag `{flag}`; {WINDOW}"))),
            word => {
                if file.is_some() {
                    return WindowArgs::Usage(usage(&format!("`{word}`: only one FILE; {WINDOW}")));
                }
                if !is_file(Path::new(word)) {
                    return WindowArgs::Usage(usage(&format!("`{word}` is no command and no existing file; {WINDOW}")));
                }
                file = Some(PathBuf::from(word));
            }
        }
    }
    WindowArgs::Window { cpu, recent, file }
}

/// Arguments and the process's streams in, the exit code out; no diagnostics of its own (see [`run_process`]).
#[cfg_attr(not(feature = "viewer"), allow(unused_variables))]
pub fn run_streams(args: &[String], input: &mut dyn BufRead, output: &mut dyn Write) -> i32 {
    #[cfg(feature = "viewer")]
    if let Some((command, rest)) = args.split_first()
        && command == "command"
        && let Ok(parsed) = parse(rest)
        && parsed.stdin
    {
        return drive::session(&parsed, input, output);
    }
    let result = run(args);
    let written = output.write_all(result.stdout.as_bytes()).and_then(|()| output.flush());
    if written.is_err() { 1 } else { result.exit }
}

enum EditOp {
    Rename(String, String),
    Visible(String, bool),
    Set(String, String, String),
}

#[derive(Default)]
struct Parsed {
    positional: Vec<String>,
    providers: Vec<String>,
    references: References,
    layer: Option<String>,
    expect_revision: Option<u64>,
    save: Option<PathBuf>,
    overwrite: bool,
    cancel: bool,
    json: bool,
    edits: Vec<EditOp>,
    expect_names: Vec<(String, String)>,
    expect_visible: Vec<(String, bool)>,
    /// `--diag-dir DIR` (lane SMB-OBSERVE-DIAG-SINK-1).
    diag_dir: Option<PathBuf>,
    diag: Option<DiagSink>,
    png: bool,
    jpeg: bool,
    /// develop: `--tiff` and its options (lane SMB-DEVELOP-EXPORT-TIFF).
    tiff: bool,
    compression: Option<String>,
    predictor: bool,
    byte_order: Option<String>,
    bigtiff: bool,
    dpi: Option<u32>,
    colour_space: Option<String>,
    /// develop: `--dng` and its options (lane SMB-DEVELOP-DNG-WRITER).
    dng: bool,
    dng_compression: Option<String>,
    dng_preview: Option<String>,
    dng_xmp: Option<PathBuf>,
    dng_allow_dropped: bool,
    quality: Option<u8>,
    /// develop: `--adjust CONTROL VALUE` (value kept as text; parsed as a number by `develop`).
    adjust: Vec<(String, String)>,
    /// develop: export stage flags in command-line order (lane SMB-LR-EXPORT-GUI-1).
    stage: Vec<StageArg>,
    threads: Option<usize>,
    depth: Option<u8>,
    /// export and batch (lane SMB-DOC-EXPORT-1): `--recipe FILE` (one for export, any number for batch), `--psd`,
    /// `--crop X,Y,W,H`, `--cmyk-profile FILE`, `--intent NAME`, `--no-bpc`.
    recipes: Vec<PathBuf>,
    psd: bool,
    crop: Option<[u32; 4]>,
    cmyk_profile: Option<PathBuf>,
    intent: Option<String>,
    no_bpc: bool,
    /// export-sequence (lane SMB-PR-SEQ-EXPORT-UI-1): `--sequence`, `--preset`, `--in` / `--out` (ticks, kept as
    /// text and checked by the command), `--output`, `--media FILE`..., `--audio FILE`... (R44 F-R44-2), `--width`,
    /// `--height`.
    sequence: Option<String>,
    preset: Option<String>,
    in_tick: Option<String>,
    out_tick: Option<String>,
    output: Option<PathBuf>,
    media: Vec<PathBuf>,
    audio: Vec<PathBuf>,
    /// deliver (lane SMB-DELIVERY-QUEUE-1): `--item JSON`... in order.
    items: Vec<String>,
    width: Option<u32>,
    height: Option<u32>,
    /// state, command, undo (lane SMB-HARNESS-DRIVE-1): the caller's attribution and the command.
    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    actor: Option<String>,
    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    session: Option<String>,
    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    owner: Option<String>,
    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    access_space: Option<String>,
    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    command_id: Option<String>,
    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    params: Vec<(String, String)>,
    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    stdin: bool,
    /// new (lane SMB-DOC-NEW-1): `--profile`, `--size WxH`, `--unit`, `--colour-mode`, `--bits`, `--name`;
    /// kept as text and checked by the command, so a bad value is its typed refusal.
    profile: Option<String>,
    size: Option<String>,
    unit: Option<String>,
    colour_mode: Option<String>,
    bits: Option<String>,
    name: Option<String>,
}

/// One develop export stage flag (lane SMB-LR-EXPORT-GUI-1), mapped one to one onto the export
/// dialog's fields (`Viewer::set_develop_export_field`, ids `develop.export.<key>`), so a command line
/// and the window build the same `ExportStage`:
/// `--export-set KEY VALUE` writes field KEY (the stage starts with every group off, as in the dialog);
/// `--long-edge N` = stage on, constrain_size, resize_type LongEdge, max_width N; `--sharpen MEDIA:AMOUNT` (screen|glossy|matte : low|standard|high) = stage on,
/// output sharpening on with that media and level 1|2|3; `--watermark FILE` = stage on, use_watermark,
/// the PNG / JPEG graphic loaded like the dialog's file dialog does.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
enum StageArg {
    Set(String, String),
    Watermark(PathBuf),
}

fn stage_on() -> StageArg {
    StageArg::Set("stage".into(), "true".into())
}

fn sharpen_args(value: &str) -> Result<Vec<StageArg>, String> {
    let bad = || format!("--sharpen must be screen|glossy|matte:low|standard|high, got `{value}`");
    let (media, amount) = value.split_once(':').ok_or_else(bad)?;
    let media = match media {
        "screen" => "Screen",
        "glossy" => "Glossy",
        "matte" => "Matte",
        _ => return Err(bad()),
    };
    let level = match amount {
        "low" => "1",
        "standard" => "2",
        "high" => "3",
        _ => return Err(bad()),
    };
    let set = |k: &str, v: &str| StageArg::Set(k.into(), v.into());
    Ok(vec![stage_on(), set("output_sharpening_enabled", "true"), set("output_sharpening_media", media), set("output_sharpening_level", level)])
}

fn boolean(s: &str) -> Result<bool, String> {
    match s {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(format!("expected true or false, got `{other}`")),
    }
}

fn parse(args: &[String]) -> Result<Parsed, String> {
    let mut p = Parsed::default();
    let mut i = 0;
    let take = |i: &mut usize, what: &str| -> Result<String, String> {
        let v = args.get(*i).ok_or_else(|| format!("missing {what}"))?;
        *i = i.saturating_add(1);
        Ok(v.clone())
    };
    while let Some(arg) = args.get(i).cloned() {
        i = i.saturating_add(1);
        match arg.as_str() {
            "--provider" => p.providers.push(take(&mut i, "provider id")?),
            "--references" => {
                p.references = match take(&mut i, "references mode")?.as_str() {
                    "unresolved" => References::Unresolved,
                    "trust_all" => References::TrustAll,
                    other => return Err(format!("unknown references mode `{other}`")),
                }
            }
            "--layer" => p.layer = Some(take(&mut i, "layer id")?),
            "--expect-revision" => {
                p.expect_revision =
                    Some(take(&mut i, "revision")?.parse::<u64>().map_err(|_| "revision must be an unsigned integer".to_string())?)
            }
            "--save" => p.save = Some(PathBuf::from(take(&mut i, "output path")?)),
            "--diag-dir" => {
                let dir = take(&mut i, "diag dir")?;
                if dir.is_empty() {
                    return Err("--diag-dir needs a directory, got an empty value".to_string());
                }
                p.diag_dir = Some(PathBuf::from(dir));
            }
            "--overwrite" => p.overwrite = true,
            "--cancel" => p.cancel = true,
            "--json" => p.json = true,
            "--png" => p.png = true,
            "--jpeg" => p.jpeg = true,
            "--tiff" => p.tiff = true,
            "--dng" => p.dng = true,
            "--dng-compression" => p.dng_compression = Some(take(&mut i, "dng compression (none|ljpeg)")?),
            "--dng-preview" => p.dng_preview = Some(take(&mut i, "dng preview (none|medium|full)")?),
            "--dng-xmp" => p.dng_xmp = Some(PathBuf::from(take(&mut i, "XMP packet path")?)),
            "--dng-allow-dropped" => p.dng_allow_dropped = true,
            "--compression" => p.compression = Some(take(&mut i, "compression (none|lzw|zip)")?),
            "--predictor" => p.predictor = true,
            "--byte-order" => p.byte_order = Some(take(&mut i, "byte order (le|be)")?),
            "--bigtiff" => p.bigtiff = true,
            "--dpi" => p.dpi = Some(take(&mut i, "dpi")?.parse::<u32>().map_err(|_| "dpi must be an unsigned integer".to_string())?),
            "--colour-space" => p.colour_space = Some(take(&mut i, "colour space (srgb|display-p3|adobe-rgb|prophoto)")?),
            "--quality" => {
                p.quality = Some(
                    take(&mut i, "quality")?
                        .parse::<u8>()
                        .ok()
                        .filter(|q| (1..=100).contains(q))
                        .ok_or_else(|| "quality must be an integer in 1..=100".to_string())?,
                )
            }
            "--adjust" => {
                let control = take(&mut i, "develop control id")?;
                p.adjust.push((control, take(&mut i, "value")?));
            }
            "--export-set" => {
                let key = take(&mut i, "export setting key")?;
                p.stage.push(StageArg::Set(key, take(&mut i, "value")?));
            }
            "--long-edge" => {
                let edge = take(&mut i, "long edge")?;
                p.stage.extend([
                    stage_on(),
                    StageArg::Set("constrain_size".into(), "true".into()),
                    StageArg::Set("resize_type".into(), "LongEdge".into()),
                    StageArg::Set("max_width".into(), edge),
                ]);
            }
            "--sharpen" => p.stage.extend(sharpen_args(&take(&mut i, "sharpening (media:amount)")?)?),
            "--watermark" => {
                let file = PathBuf::from(take(&mut i, "watermark graphic path")?);
                p.stage.extend([stage_on(), StageArg::Set("use_watermark".into(), "true".into()), StageArg::Watermark(file)]);
            }
            "--actor" => p.actor = Some(take(&mut i, "actor id")?),
            "--session" => p.session = Some(take(&mut i, "session id")?),
            "--owner" => p.owner = Some(take(&mut i, "owner id")?),
            "--access-space" => p.access_space = Some(take(&mut i, "access space id")?),
            "--command-id" => p.command_id = Some(take(&mut i, "command id")?),
            "--param" => {
                let key = take(&mut i, "parameter key")?;
                p.params.push((key, take(&mut i, "parameter value")?));
            }
            "--stdin" => p.stdin = true,
            "--recipe" => p.recipes.push(PathBuf::from(take(&mut i, "recipe file")?)),
            "--psd" => p.psd = true,
            "--crop" => {
                let text = take(&mut i, "crop X,Y,W,H")?;
                let v: Vec<u32> = text.split(',').map(|s| s.trim().parse::<u32>()).collect::<Result<_, _>>().map_err(|_| format!("--crop must be X,Y,W,H whole pixels, got `{text}`"))?;
                p.crop = Some(<[u32; 4]>::try_from(v).map_err(|_| format!("--crop must be X,Y,W,H whole pixels, got `{text}`"))?);
            }
            "--cmyk-profile" => p.cmyk_profile = Some(PathBuf::from(take(&mut i, "CMYK ICC profile")?)),
            "--intent" => p.intent = Some(take(&mut i, "rendering intent")?),
            "--no-bpc" => p.no_bpc = true,
            "--sequence" => p.sequence = Some(take(&mut i, "sequence id")?),
            "--preset" => p.preset = Some(take(&mut i, "export preset id")?),
            "--in" => p.in_tick = Some(take(&mut i, "in tick")?),
            "--out" => p.out_tick = Some(take(&mut i, "out tick")?),
            "--output" => p.output = Some(PathBuf::from(take(&mut i, "output path")?)),
            "--media" => p.media.push(PathBuf::from(take(&mut i, "media file path")?)),
            "--audio" => p.audio.push(PathBuf::from(take(&mut i, "audio file path")?)),
            "--item" => p.items.push(take(&mut i, "delivery item JSON")?),
            "--width" => p.width = Some(take(&mut i, "width")?.parse::<u32>().ok().filter(|w| *w > 0).ok_or_else(|| "width must be a positive integer".to_string())?),
            "--height" => p.height = Some(take(&mut i, "height")?.parse::<u32>().ok().filter(|h| *h > 0).ok_or_else(|| "height must be a positive integer".to_string())?),
            "--profile" => p.profile = Some(take(&mut i, "profile (vector|raster|design|layout|board)")?),
            "--size" => p.size = Some(take(&mut i, "size WxH")?),
            "--unit" => p.unit = Some(take(&mut i, "unit (px|pt|mm|in)")?),
            "--colour-mode" => p.colour_mode = Some(take(&mut i, "colour mode")?),
            "--bits" => p.bits = Some(take(&mut i, "bits per channel")?),
            "--name" => p.name = Some(take(&mut i, "artboard name")?),
            "--threads" => {
                p.threads = Some(take(&mut i, "thread count")?.parse::<usize>().map_err(|_| "threads must be an unsigned integer".to_string())?)
            }
            "--depth" => {
                p.depth = Some(match take(&mut i, "depth")?.as_str() {
                    "8" => 8,
                    "16" => 16,
                    other => return Err(format!("depth must be 8 or 16, got `{other}`")),
                })
            }
            "--rename" => {
                let layer = take(&mut i, "layer id")?;
                p.edits.push(EditOp::Rename(layer, take(&mut i, "name")?));
            }
            "--visible" => {
                let layer = take(&mut i, "layer id")?;
                p.edits.push(EditOp::Visible(layer, boolean(&take(&mut i, "true|false")?)?));
            }
            "--set" => {
                let layer = take(&mut i, "layer id")?;
                let control = take(&mut i, "control id")?;
                p.edits.push(EditOp::Set(layer, control, take(&mut i, "value")?));
            }
            "--expect-name" => {
                let layer = take(&mut i, "layer id")?;
                p.expect_names.push((layer, take(&mut i, "name")?));
            }
            "--expect-visible" => {
                let layer = take(&mut i, "layer id")?;
                p.expect_visible.push((layer, boolean(&take(&mut i, "true|false")?)?));
            }
            flag if flag.starts_with("--") => return Err(format!("unknown flag `{flag}`")),
            _ => p.positional.push(arg),
        }
    }
    Ok(p)
}

fn out(exit: i32, value: &Value) -> CliOutput {
    CliOutput { exit, stdout: format!("{}\n", serde_json::to_string_pretty(value).unwrap_or_default()) }
}

fn usage(message: &str) -> CliOutput {
    out(2, &json!({"schema":crate::SCHEMA,"ok":false,"error":"usage","message":message,"hint":"run `help`"}))
}

fn refused(command: &str, error: &HarnessError) -> CliOutput {
    out(1, &json!({"schema":crate::SCHEMA,"command":command,"ok":false,"verdict":"fail","error":error.code(),"detail":error.to_string()}))
}

/// A command's name in the closed table, never the text someone typed where a command goes.
fn command_token(command: &str) -> &'static str {
    COMMANDS.iter().find(|c| c.name == command).map_or("unknown", |c| c.name)
}

/// The binaries' entry (lane SMB-OBSERVE-DIAG-SINK-1): [`run_streams`] with the process's diagnostics started around it,
/// in `--diag-dir`, else the default the manual names, with the panic hook. In-process callers use [`run`] or
/// [`run_streams`], which reach a diag dir only when told one.
pub fn run_process(args: &[String], input: &mut dyn BufRead, output: &mut dyn Write) -> i32 {
    let explicit = args.iter().position(|a| a == "--diag-dir").and_then(|i| args.get(i.saturating_add(1))).map(PathBuf::from);
    let sink = diag_sink::start_process(explicit);
    let command = args.first().map_or("help", |c| command_token(c));
    sink.record_run_start(command);
    let exit = run_streams(args, input, output);
    sink.record_run_end(command, exit);
    exit
}

/// Runs one command line (without the program name).
pub fn run(args: &[String]) -> CliOutput {
    let Some((command, rest)) = args.split_first() else {
        return help(&Parsed::default());
    };
    let command = command.as_str();
    if matches!(command, "--help" | "-h") {
        return help(&Parsed::default());
    }
    let mut parsed = match parse(rest) {
        Ok(p) => p,
        Err(m) => return usage(&m),
    };
    // A sink of this command's own, unless it is the process's: that one has its start and end from run_process.
    let process = diag_sink::process_sink();
    parsed.diag = parsed.diag_dir.as_deref().filter(|dir| process.as_ref().is_none_or(|p| p.dir() != *dir)).map(DiagSink::open);
    let own = parsed.diag.clone();
    if let Some(sink) = &own {
        sink.record_run_start(command_token(command));
    }
    let output = dispatch(command, parsed);
    if let Some(sink) = &own {
        sink.record_run_end(command_token(command), output.exit);
    }
    output
}

fn dispatch(command: &str, parsed: Parsed) -> CliOutput {
    match command {
        "help" => help(&parsed),
        #[cfg(feature = "viewer")]
        "state" | "command" | "undo" => drive::one_shot(command, &parsed),
        #[cfg(not(feature = "viewer"))]
        "state" | "command" | "undo" => out(1, &json!({"schema":crate::SCHEMA,"command":command,"ok":false,"verdict":"fail","error":"feature_unavailable","detail":{"feature":"viewer"}})),
        "health" => health(&parsed),
        "descriptors" | "providers" => with_harness(command, &parsed, |h| {
            if command == "descriptors" {
                match h.collect_descriptors() {
                    Ok(d) => out(0, &json!({"schema":crate::SCHEMA,"command":command,"ok":true,"descriptors":d})),
                    Err(e) => refused(command, &e),
                }
            } else {
                out(
                    0,
                    &json!({"schema":crate::SCHEMA,"command":command,"ok":true,"available":crate::AVAILABLE_PROVIDERS,"selected":h.selection().providers}),
                )
            }
        }),
        "open" | "panel" | "edit" | "verify" => {
            let Some(package) = parsed.positional.first().map(PathBuf::from) else {
                return usage("missing PACKAGE path");
            };
            if parsed.positional.len() > 1 {
                return usage("only one PACKAGE path is accepted");
            }
            with_harness(command, &parsed, |h| execute(command, h, &parsed, &package))
        }
        "new" => {
            let [output] = parsed.positional.as_slice() else {
                return usage("new needs exactly one OUT path");
            };
            let output = PathBuf::from(output);
            if parsed.actor.is_none() || parsed.session.is_none() {
                return usage("--actor ID and --session ID are required; there is no default actor");
            }
            if parsed.profile.is_none() {
                return usage("new needs --profile vector|raster|design|layout|board");
            }
            with_harness(command, &parsed, |h| execute_new(h, &parsed, &output))
        }
        "import" => {
            let Some(input) = parsed.positional.first().map(PathBuf::from) else {
                return usage("missing SOURCE path");
            };
            if parsed.positional.len() > 1 {
                return usage("only one SOURCE path is accepted");
            }
            if let Some(save) = &parsed.save
                && !parsed.overwrite
                && same_file(save, &input)
            {
                return usage("--save names the SOURCE file; pass --overwrite to replace it, or save to another path");
            }
            with_harness(command, &parsed, |h| execute_import(h, &parsed, &input))
        }
        "export" => {
            let [source, output] = parsed.positional.as_slice() else {
                return usage("export needs SOURCE and OUT paths");
            };
            let (source_path, output_path) = (PathBuf::from(source), PathBuf::from(output));
            match export_recipe_args(&parsed) {
                Err(message) => return usage(&message),
                Ok(Some(recipe)) => {
                    if !parsed.overwrite && same_file(&output_path, &source_path) {
                        return usage("OUT names the SOURCE file; pass --overwrite to replace it, or export to another path");
                    }
                    return execute_export_recipe(&source_path, &output_path, recipe, parsed.overwrite);
                }
                Ok(None) => {}
            }
            let format = match (parsed.png, parsed.jpeg, parsed.quality) {
                (true, false, None) => ExportChoice::Png,
                (true, false, Some(_)) => return usage("--quality applies to --jpeg only"),
                (false, true, q) => ExportChoice::Jpeg(q.unwrap_or(DEFAULT_JPEG_QUALITY)),
                _ => return usage("export needs exactly one of --png, --jpeg"),
            };
            let (source, output) = (PathBuf::from(source), PathBuf::from(output));
            if !parsed.overwrite && same_file(&output, &source) {
                return usage("OUT names the SOURCE file; pass --overwrite to replace it, or export to another path");
            }
            execute_export(&source, &output, format, parsed.overwrite)
        }
        "develop" => {
            let [source, output] = parsed.positional.as_slice() else {
                return usage("develop needs SOURCE and OUT paths");
            };
            let tiff_options = parsed.compression.is_some()
                || parsed.predictor
                || parsed.byte_order.is_some()
                || parsed.bigtiff
                || parsed.dpi.is_some()
                || parsed.colour_space.is_some();
            let dng_options = parsed.dng_compression.is_some() || parsed.dng_preview.is_some() || parsed.dng_xmp.is_some() || parsed.dng_allow_dropped;
            let format = match (parsed.png, parsed.jpeg, parsed.quality, parsed.depth) {
                (false, false, None, None) if parsed.dng && !parsed.tiff && !tiff_options => match dng_choice(&parsed) {
                    Ok(choice) => choice,
                    Err(message) => return usage(&message),
                },
                _ if parsed.dng => return usage("--dng is exclusive with --png, --jpeg, --tiff, --quality, --depth and the TIFF options"),
                _ if dng_options => return usage("--dng-compression, --dng-preview, --dng-xmp and --dng-allow-dropped apply to --dng only"),
                (false, false, q, depth) if parsed.tiff => {
                    if q.is_some() {
                        return usage("--quality applies to --jpeg only");
                    }
                    match tiff_choice(&parsed, depth) {
                        Ok(choice) => choice,
                        Err(message) => return usage(&message),
                    }
                }
                _ if parsed.tiff => return usage("develop needs exactly one of --png, --jpeg, --tiff, --dng"),
                _ if tiff_options => return usage("--compression, --predictor, --byte-order, --bigtiff, --dpi and --colour-space apply to --tiff only"),
                (true, false, None, depth) => DevelopChoice::Png(depth.unwrap_or(16)),
                (true, false, Some(_), _) => return usage("--quality applies to --jpeg only"),
                (false, true, _, Some(_)) => return usage("--depth applies to --png only (JPEG is 8-bit)"),
                (false, true, q, None) => DevelopChoice::Jpeg(q.unwrap_or(DEFAULT_JPEG_QUALITY)),
                _ => return usage("develop needs exactly one of --png, --jpeg, --tiff, --dng"),
            };
            let mut adjust = Vec::with_capacity(parsed.adjust.len());
            for (control, text) in &parsed.adjust {
                // A number that is out of range (or NaN/inf) is develop's typed refusal, not a usage error.
                match text.parse::<f64>() {
                    Ok(v) => adjust.push((control.clone(), v)),
                    Err(_) => return usage(&format!("--adjust {control}: `{text}` is not a number")),
                }
            }
            let (source, output) = (PathBuf::from(source), PathBuf::from(output));
            if !parsed.overwrite && same_file(&output, &source) {
                return usage("OUT names the SOURCE file; pass --overwrite to replace it, or develop to another path");
            }
            execute_develop(&source, &output, format, &adjust, &parsed.stage, parsed.threads, parsed.overwrite)
        }
        "deliver" => {
            let [package] = parsed.positional.as_slice() else {
                return usage("deliver needs exactly one PACKAGE path");
            };
            if parsed.items.is_empty() {
                return usage("deliver needs at least one --item JSON");
            }
            execute_deliver(Path::new(package), &parsed.items, &parsed.media, &parsed.audio, parsed.width.unwrap_or(1920), parsed.height.unwrap_or(1080))
        }
        "export-sequence" => {
            let [package] = parsed.positional.as_slice() else {
                return usage("export-sequence needs exactly one PACKAGE path");
            };
            let Some(sequence) = parsed.sequence.clone() else {
                return usage("export-sequence needs --sequence ID");
            };
            let Some(preset) = parsed.preset.clone() else {
                return usage("export-sequence needs --preset ID");
            };
            let Some(output) = parsed.output.clone() else {
                return usage("export-sequence needs --output PATH");
            };
            let tick = |text: Option<&str>, flag: &str| -> Result<Option<u64>, CliOutput> {
                text.map(|t| t.parse::<u64>().map_err(|_| usage(&format!("{flag} must be a tick count (unsigned integer, 254016000000 per second), got `{t}`")))).transpose()
            };
            let (in_tick, out_tick) = match (tick(parsed.in_tick.as_deref(), "--in"), tick(parsed.out_tick.as_deref(), "--out")) {
                (Ok(a), Ok(b)) => (a, b),
                (Err(o), _) | (_, Err(o)) => return o,
            };
            if in_tick.is_some() != out_tick.is_some() {
                return usage("--in and --out go together");
            }
            let args = SequenceExport {
                sequence,
                preset,
                in_tick,
                out_tick,
                output,
                overwrite: parsed.overwrite,
                media: parsed.media.clone(),
                audio: parsed.audio.clone(),
                width: parsed.width.unwrap_or(1920),
                height: parsed.height.unwrap_or(1080),
            };
            execute_export_sequence(Path::new(package), &args)
        }
        "batch" => {
            let [job] = parsed.positional.as_slice() else {
                return usage("batch needs exactly one JOB.json path");
            };
            execute_batch(&parsed, Path::new(job))
        }
        "action" => match parsed.positional.as_slice() {
            [sub, set] if sub == "check" => execute_action_check(Path::new(set)),
            _ => usage("action needs `check SET.json`"),
        },
        other => usage(&format!("unknown command `{other}`")),
    }
}

/// A typed failure of `batch` / `action` before any operation ran (exit 1).
fn failed(command: &str, error: &str, detail: Value) -> CliOutput {
    out(1, &json!({"schema":crate::SCHEMA,"command":command,"ok":false,"verdict":"fail","error":error,"detail":detail}))
}

/// `batch JOB.json` (lane SMB-PS-ACTIONS-1): decode the portable job strictly, run it headless
/// through `hsk_studio_harness_core::batch::run_batch` and print the receipt set.
fn execute_batch(parsed: &Parsed, job_path: &Path) -> CliOutput {
    use hsk_studio_harness_core::batch::{BatchJob, BatchPorts};
    let bytes = match std::fs::read(job_path) {
        Ok(b) => b,
        Err(_) => return failed("batch", "job_unreadable", Value::Null),
    };
    let job = match BatchJob::decode(&bytes) {
        Ok(j) => j,
        Err(e) => return failed("batch", e.code, json!({"path": e.path})),
    };
    with_harness("batch", parsed, |h| {
        let cancel = CancellationToken::default();
        if parsed.cancel {
            cancel.cancel();
        }
        #[cfg(feature = "viewer")]
        let mut targets = {
            let mut targets = crate::view::doc_export::RecipeTargets::new(asset_local_test_context());
            for path in &parsed.recipes {
                let added = crate::view::doc_export::DocExportRecipe::read(path, &cancel).and_then(|r| targets.insert(r));
                if let Err(r) = added {
                    return failed("batch", r.code, json!({"recipe": path.to_string_lossy(), "message": r.detail}));
                }
            }
            targets
        };
        #[cfg(not(feature = "viewer"))]
        {
            if !parsed.recipes.is_empty() {
                return failed("batch", "feature_unavailable", json!({"feature":"viewer"}));
            }
        }
        #[allow(unused_mut)]
        let mut ports = BatchPorts::new(asset_local_test_context());
        #[cfg(feature = "viewer")]
        {
            ports.exporter = Some(&mut targets);
        }
        #[cfg(feature = "viewer")]
        let result = hsk_studio_harness_core::batch::run_batch_with_restructure(h, &job, ports, &cancel, Some(crate::view::Viewer::restructure_with_prune));
        #[cfg(not(feature = "viewer"))]
        let result = hsk_studio_harness_core::batch::run_batch(h, &job, ports, &cancel);
        match result {
            Err(refusal) => failed("batch", refusal.code, refusal.detail),
            Ok(report) => {
                let ran = !report.receipts.is_empty();
                let ok = ran && report.stopped.is_none() && report.receipts.iter().all(|r| r.outcome == "succeeded");
                let verdict = if !ran {
                    "nothing_checked"
                } else if ok {
                    "pass"
                } else {
                    "fail"
                };
                out(i32::from(!ok), &json!({"schema":crate::SCHEMA,"command":"batch","ok":ok,"verdict":verdict,"report":report.to_json()}))
            }
        }
    })
}

/// `action check SET.json` (lane SMB-PS-ACTIONS-1): strict decode, then the automation validators.
fn execute_action_check(set_path: &Path) -> CliOutput {
    use hsk_studio_harness_core::action::{ActionSet, Severity, validate_set};
    let bytes = match std::fs::read(set_path) {
        Ok(b) => b,
        Err(_) => return failed("action check", "action_set_unreadable", Value::Null),
    };
    let set = match ActionSet::decode(&bytes) {
        Ok(s) => s,
        Err(e) => return failed("action check", e.code, json!({"path": e.path})),
    };
    let diagnostics = validate_set(&set);
    let ok = diagnostics.iter().all(|d| d.severity != Severity::Error);
    let unresolvable: Vec<Value> = set
        .actions
        .iter()
        .flat_map(|a| a.steps.iter().filter(|s| s.command().is_none()).map(|s| json!({"action_id": a.action_id, "step_index": s.index, "command_id": s.command_id})))
        .collect();
    out(
        i32::from(!ok),
        &json!({
            "schema":crate::SCHEMA,"command":"action check","ok":ok,"verdict":if ok { "pass" } else { "fail" },
            "action_set_id": set.action_set_id, "actions": set.actions.len(),
            "steps": set.actions.iter().map(|a| a.steps.len()).sum::<usize>(),
            "diagnostics": diagnostics.iter().map(|d| d.to_json()).collect::<Vec<_>>(),
            "unresolvable": unresolvable,
        }),
    )
}

#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
enum DevelopChoice {
    Png(u8),
    Jpeg(u8),
    /// depth, compression (0 none, 1 lzw, 2 zip), predictor, colour space (0 srgb, 1 display-p3, 2 adobe-rgb, 3 prophoto),
    /// big-endian, BigTIFF, dpi.
    Tiff { depth: u8, compression: u8, predictor: bool, colour_space: u8, big_endian: bool, big_tiff: bool, dpi: Option<u32> },
    /// compression (0 none, 1 lossless JPEG), preview (0 none, 1 medium, 2 full size), XMP packet path, allow dropped features.
    Dng { compression: u8, preview: u8, xmp: Option<PathBuf>, allow_dropped: bool },
}

/// `--dng [--dng-compression none|ljpeg] [--dng-preview none|medium|full] [--dng-xmp FILE] [--dng-allow-dropped]`;
/// defaults uncompressed, medium preview. The XMP packet (the develop recipe as `crs:` keys, written by the lrcat
/// XMP codec) is embedded verbatim; develop validates it and every other refusal.
fn dng_choice(parsed: &Parsed) -> Result<DevelopChoice, String> {
    let compression = match parsed.dng_compression.as_deref() {
        None | Some("none") => 0,
        Some("ljpeg") => 1,
        Some(other) => return Err(format!("--dng-compression must be none or ljpeg, got `{other}`")),
    };
    let preview = match parsed.dng_preview.as_deref() {
        None | Some("medium") => 1,
        Some("none") => 0,
        Some("full") => 2,
        Some(other) => return Err(format!("--dng-preview must be none, medium or full, got `{other}`")),
    };
    Ok(DevelopChoice::Dng { compression, preview, xmp: parsed.dng_xmp.clone(), allow_dropped: parsed.dng_allow_dropped })
}

/// `--tiff [--depth 8|16] [--compression none|lzw|zip] [--predictor] [--byte-order le|be] [--bigtiff] [--dpi N]
/// [--colour-space srgb|display-p3|adobe-rgb|prophoto]`; defaults 16-bit, uncompressed, little-endian, sRGB.
/// The predictor needs a compression; develop decides every other refusal (profile missing for Adobe RGB / ProPhoto).
fn tiff_choice(parsed: &Parsed, depth: Option<u8>) -> Result<DevelopChoice, String> {
    let compression = match parsed.compression.as_deref() {
        None | Some("none") => 0,
        Some("lzw") => 1,
        Some("zip") => 2,
        Some(other) => return Err(format!("--compression must be none, lzw or zip, got `{other}`")),
    };
    let colour_space = match parsed.colour_space.as_deref() {
        None | Some("srgb") => 0,
        Some("display-p3") => 1,
        Some("adobe-rgb") => 2,
        Some("prophoto") => 3,
        Some(other) => return Err(format!("--colour-space must be srgb, display-p3, adobe-rgb or prophoto, got `{other}`")),
    };
    let big_endian = match parsed.byte_order.as_deref() {
        None | Some("le") => false,
        Some("be") => true,
        Some(other) => return Err(format!("--byte-order must be le or be, got `{other}`")),
    };
    if parsed.predictor && compression == 0 {
        return Err("--predictor needs --compression lzw or zip".to_string());
    }
    Ok(DevelopChoice::Tiff { depth: depth.unwrap_or(16), compression, predictor: parsed.predictor, colour_space, big_endian, big_tiff: parsed.bigtiff, dpi: parsed.dpi })
}

/// `develop SOURCE OUT (--png [--depth 8|16] | --jpeg [--quality N]) [--adjust CONTROL VALUE]... [--threads N]`
/// (lane SMB-HARNESS-DEVELOP-EXPORT): open the camera raw / DNG like the viewer, apply every
/// `--adjust` as ONE develop step through the viewer (chronicle `tiles` commit, undoable), then
/// `develop_to_output` and encode with the sRGB-v4 profile embedded. Refusals carry their stable code.
#[cfg(feature = "viewer")]
fn execute_develop(source: &Path, output: &Path, format: DevelopChoice, adjust: &[(String, f64)], stage: &[StageArg], threads: Option<usize>, overwrite: bool) -> CliOutput {
    use crate::view::{Viewer, develop::DevelopExport, render::Prefer};
    use hsk_studio_develop::OutputDepth;
    let fail = |error: &str, detail: Value| out(1, &json!({"schema":crate::SCHEMA,"command":"develop","ok":false,"verdict":"fail","error":error,"detail":detail}));
    let mut viewer = Viewer::new(Prefer::Cpu);
    if let Err(detail) = viewer.open(source) {
        let code = viewer.run().ops().last().and_then(|op| op["error"].as_str().map(str::to_string)).unwrap_or_else(|| "open_failed".into());
        return fail(&code, json!({"stage":"open","message":detail}));
    }
    if !viewer.develop_available() {
        return fail("not_a_raw_document", json!({"stage":"open","source_format":viewer.receipt().map(|r| r["source_format"].clone())}));
    }
    if let Some(n) = threads
        && let Err(r) = viewer.set_develop_threads(n)
    {
        return fail(r.code, json!({"stage":"threads","message":r.detail}));
    }
    let mut step = Value::Null;
    if !adjust.is_empty() {
        let changes: Vec<(&str, f64)> = adjust.iter().map(|(c, v)| (c.as_str(), *v)).collect();
        match viewer.set_develop_many(&changes) {
            Ok(revision) => step = json!({"revision": revision, "history": viewer.run().history()}),
            Err(r) => return fail(r.code, json!({"stage":"adjust","message":r.detail})),
        }
    }
    // Export stage flags, in order, through the dialog's own field path (lane SMB-LR-EXPORT-GUI-1).
    for arg in stage {
        let (result, what) = match arg {
            StageArg::Set(key, value) => (viewer.set_develop_export_field(&format!("develop.export.{key}"), value), key.clone()),
            StageArg::Watermark(path) => (viewer.load_develop_watermark(path), "watermark".to_owned()),
        };
        if let Err(r) = result {
            return fail(r.code, json!({"stage":"export_stage","setting":what,"message":r.detail}));
        }
    }
    if let DevelopChoice::Dng { xmp: Some(path), .. } = &format {
        // Read within the DNG XMP budget (checked before reading); develop validates the packet itself.
        let packet = match std::fs::metadata(path) {
            Ok(m) if m.len() <= hsk_studio_develop::dng_write::MAX_XMP_BYTES as u64 => std::fs::read(path).ok(),
            Ok(_) => return fail("limit_xmp_bytes", json!({"stage":"xmp"})),
            Err(_) => None,
        };
        let Some(packet) = packet else {
            return fail("xmp_unreadable", json!({"stage":"xmp"}));
        };
        if let Err(r) = viewer.set_develop_dng_xmp(Some(packet)) {
            return fail(r.code, json!({"stage":"xmp","message":r.detail}));
        }
    }
    let format = match format {
        DevelopChoice::Dng { compression, preview, allow_dropped, .. } => {
            use hsk_studio_develop::{DngCompression, DngPreview};
            DevelopExport::Dng {
                compression: if compression == 1 { DngCompression::LosslessJpeg } else { DngCompression::None },
                preview: match preview {
                    0 => DngPreview::None,
                    2 => DngPreview::FullSize,
                    _ => DngPreview::Medium,
                },
                allow_dropped,
            }
        }
        DevelopChoice::Png(16) => DevelopExport::Png { depth: OutputDepth::Sixteen },
        DevelopChoice::Png(_) => DevelopExport::Png { depth: OutputDepth::Eight },
        DevelopChoice::Jpeg(quality) => DevelopExport::Jpeg { quality },
        DevelopChoice::Tiff { depth, compression, predictor, colour_space, big_endian, big_tiff, dpi } => {
            use hsk_studio_develop::{ExportColourSpace, TiffCompression};
            DevelopExport::Tiff {
                depth: if depth == 8 { OutputDepth::Eight } else { OutputDepth::Sixteen },
                compression: match compression {
                    1 => TiffCompression::Lzw,
                    2 => TiffCompression::Deflate,
                    _ => TiffCompression::None,
                },
                predictor,
                colour_space: match colour_space {
                    1 => ExportColourSpace::DisplayP3,
                    2 => ExportColourSpace::AdobeRgb,
                    3 => ExportColourSpace::ProPhoto,
                    _ => ExportColourSpace::Srgb,
                },
                big_endian,
                big_tiff,
                dpi,
            }
        }
    };
    match viewer.export_develop(output, format, overwrite) {
        Ok(report) => out(
            0,
            &json!({"schema":crate::SCHEMA,"command":"develop","ok":true,"verdict":"pass","source":source.to_string_lossy(),"step":step,"develop":viewer.develop_json(),"export":report}),
        ),
        Err(r) => fail(r.code, json!({"stage":"export","message":r.detail})),
    }
}

#[cfg(not(feature = "viewer"))]
fn execute_develop(_: &Path, _: &Path, _: DevelopChoice, _: &[(String, f64)], _: &[StageArg], _: Option<usize>, _: bool) -> CliOutput {
    out(1, &json!({"schema":crate::SCHEMA,"command":"develop","ok":false,"verdict":"fail","error":"feature_unavailable","detail":{"feature":"viewer"}}))
}

/// Reads a source file within [`crate::import::MAX_SOURCE_BYTES`] (checked before reading).
fn read_source(command: &str, input: &Path) -> Result<Vec<u8>, CliOutput> {
    let fail = |code: &str| out(1, &json!({"schema":crate::SCHEMA,"command":command,"ok":false,"verdict":"fail","error":code}));
    let len = std::fs::metadata(input).map_err(|_| fail("source_unreadable"))?.len();
    if len > crate::import::MAX_SOURCE_BYTES {
        return Err(fail("source_too_large"));
    }
    std::fs::read(input).map_err(|_| fail("source_unreadable"))
}

/// `import SOURCE [--save OUT]`: open directly, then save (or checkpoint in memory), reopen in a second
/// session and verify, exactly like `edit`.
#[cfg(feature = "import")]
fn execute_import(harness: &Harness, parsed: &Parsed, input: &Path) -> CliOutput {
    let bytes = match read_source("import", input) {
        Ok(b) => b,
        Err(o) => return o,
    };
    let cancel = CancellationToken::default();
    if parsed.cancel {
        cancel.cancel();
    }
    let mut run = harness.run(asset_local_test_context(), &cancel);
    if run.open_import(&bytes) {
        run.summary();
        let reopened = match &parsed.save {
            Some(path) => save_package(&mut run, path, parsed.overwrite) && run.reopen_path(path),
            None => match run.checkpoint() {
                Some(b) => run.reopen_bytes(&b),
                None => false,
            },
        };
        if reopened {
            run.verify_reopened();
        }
    }
    let report = run.finish("import");
    out(i32::from(report["ok"] != true), &report)
}

/// Without an importer feature the command still recognises the source and says what is missing.
#[cfg(not(feature = "import"))]
fn execute_import(_: &Harness, _: &Parsed, input: &Path) -> CliOutput {
    let bytes = match read_source("import", input) {
        Ok(b) => b,
        Err(o) => return o,
    };
    let (error, detail) = match crate::import::sniff(&bytes) {
        None => ("format_unrecognised", json!({})),
        // An Affinity file is refused the same way with or without importers (names the export route).
        Some(crate::import::SourceFormat::Affinity) => {
            let refusal = crate::import::affinity_refusal(&bytes);
            (refusal.code(), refusal.detail())
        }
        Some(f) => ("format_unavailable", json!({"format":f.name(),"feature":f.feature(),"reason":"feature_not_enabled"})),
    };
    out(1, &json!({"schema":crate::SCHEMA,"command":"import","ok":false,"verdict":"fail","error":error,"detail":{"import":detail}}))
}

/// Default JPEG quality of `export --jpeg` (the viewer button uses the same value).
const DEFAULT_JPEG_QUALITY: u8 = 90;

#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
enum ExportChoice {
    Png,
    Jpeg(u8),
}

/// The document export recipe of `export` (lane SMB-DOC-EXPORT-1): `--recipe FILE`, or the recipe flags
/// (`--tiff`, `--psd`, `--depth`, `--compression`, `--predictor`, `--dpi`, `--crop`, the stage flags `--long-edge`,
/// `--sharpen`, `--watermark`, `--export-set`, and `--cmyk-profile [--intent] [--no-bpc]`) with exactly one format.
/// `None` when none is given: the plain `--png` / `--jpeg` export runs unchanged.
#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
enum RecipeArg {
    File(PathBuf),
    Json(Value),
}

fn export_recipe_args(p: &Parsed) -> Result<Option<RecipeArg>, String> {
    let flags = p.tiff || p.psd || p.depth.is_some() || p.compression.is_some() || p.predictor || p.dpi.is_some() || !p.stage.is_empty() || p.crop.is_some() || p.cmyk_profile.is_some() || p.intent.is_some() || p.no_bpc;
    if p.recipes.len() > 1 {
        return Err("export takes one --recipe".into());
    }
    if let Some(file) = p.recipes.first() {
        if flags || p.png || p.jpeg || p.quality.is_some() {
            return Err("--recipe is exclusive with the format, stage and colour flags".into());
        }
        return Ok(Some(RecipeArg::File(file.clone())));
    }
    if !flags {
        return Ok(None);
    }
    let format = match (p.png, p.jpeg, p.tiff, p.psd) {
        (true, false, false, false) => "png",
        (false, true, false, false) => "jpeg",
        (false, false, true, false) => "tiff",
        (false, false, false, true) => "psd",
        _ => return Err("export needs exactly one of --png, --jpeg, --tiff, --psd".into()),
    };
    let mut recipe = json!({"format": format});
    if let Some(d) = p.depth {
        recipe["depth"] = json!(d);
    }
    if let Some(q) = p.quality {
        recipe["quality"] = json!(q);
    }
    if let Some(c) = &p.compression {
        recipe["compression"] = json!(c);
    }
    if p.predictor {
        recipe["predictor"] = json!(true);
    }
    if let Some([x, y, width, height]) = p.crop {
        recipe["crop"] = json!({"x": x, "y": y, "width": width, "height": height});
    }
    let mut stage = serde_json::Map::new();
    for arg in &p.stage {
        match arg {
            StageArg::Set(key, _) if key == "stage" => {}
            StageArg::Set(key, value) => {
                stage.insert(key.clone(), json!(value));
            }
            StageArg::Watermark(path) => recipe["watermark_graphic"] = json!(path.to_string_lossy()),
        }
    }
    if let Some(dpi) = p.dpi {
        stage.insert("resolution".into(), json!(dpi.to_string()));
        stage.entry("resolution_unit").or_insert_with(|| json!("ppinch"));
    }
    if !stage.is_empty() || recipe.get("watermark_graphic").is_some() {
        recipe["stage"] = Value::Object(stage);
    }
    match &p.cmyk_profile {
        Some(profile) => {
            let mut colour = json!({"space": "cmyk", "profile": profile.to_string_lossy(), "black_point_compensation": !p.no_bpc});
            if let Some(intent) = &p.intent {
                colour["intent"] = json!(intent);
            }
            recipe["colour"] = colour;
        }
        None if p.intent.is_some() || p.no_bpc => return Err("--intent and --no-bpc apply to --cmyk-profile only".into()),
        None => {}
    }
    Ok(Some(RecipeArg::Json(recipe)))
}

/// `export SOURCE OUT` with a document export recipe: open like the viewer, then `Viewer::export_document`.
#[cfg(feature = "viewer")]
fn execute_export_recipe(source: &Path, output: &Path, recipe: RecipeArg, overwrite: bool) -> CliOutput {
    use crate::view::{Viewer, doc_export::DocExportRecipe, render::Prefer};
    let fail = |error: &str, detail: Value| out(1, &json!({"schema":crate::SCHEMA,"command":"export","ok":false,"verdict":"fail","error":error,"detail":detail}));
    let cancel = CancellationToken::default();
    let recipe = match recipe {
        RecipeArg::File(path) => DocExportRecipe::read(&path, &cancel),
        RecipeArg::Json(v) => DocExportRecipe::from_json(&v, None, &cancel),
    };
    let recipe = match recipe {
        Ok(r) => r,
        Err(r) => return fail(r.code, json!({"stage":"recipe","message":r.detail})),
    };
    let mut viewer = Viewer::new(Prefer::Cpu);
    if let Err(detail) = viewer.open(source) {
        return fail("open_failed", json!({"stage":"open","message":detail}));
    }
    match viewer.export_document(output, &recipe, overwrite) {
        Ok(report) => out(0, &json!({"schema":crate::SCHEMA,"command":"export","ok":true,"verdict":"pass","source":source.to_string_lossy(),"export":report})),
        Err(r) => fail(r.code, json!({"stage":"export","message":r.detail})),
    }
}

#[cfg(not(feature = "viewer"))]
fn execute_export_recipe(_: &Path, _: &Path, _: RecipeArg, _: bool) -> CliOutput {
    out(1, &json!({"schema":crate::SCHEMA,"command":"export","ok":false,"verdict":"fail","error":"feature_unavailable","detail":{"feature":"viewer"}}))
}

/// `export SOURCE --png|--jpeg [--quality N] OUT`: open like the viewer (import or native package), render
/// with render-cpu, encode through interop-raster, decode back, write atomically to exactly OUT.
#[cfg(feature = "viewer")]
fn execute_export(source: &Path, output: &Path, format: ExportChoice, overwrite: bool) -> CliOutput {
    use crate::view::{Viewer, export::ExportFormat, render::Prefer};
    let format = match format {
        ExportChoice::Png => ExportFormat::Png,
        ExportChoice::Jpeg(quality) => ExportFormat::Jpeg { quality },
    };
    let fail = |error: &str, detail: String| {
        out(1, &json!({"schema":crate::SCHEMA,"command":"export","ok":false,"verdict":"fail","error":error,"detail":detail}))
    };
    let mut viewer = Viewer::new(Prefer::Cpu);
    if let Err(detail) = viewer.open(source) {
        return fail("open_failed", detail);
    }
    match viewer.export(output, format, overwrite) {
        Ok(report) => out(
            0,
            &json!({"schema":crate::SCHEMA,"command":"export","ok":true,"verdict":"pass","source":source.to_string_lossy(),"export":report,"receipt_source_format":viewer.receipt().map(|r| r["source_format"].clone())}),
        ),
        Err(detail) => fail("export_failed", detail),
    }
}

/// The request of `new`, from text flags: each bad value is its typed refusal, as `document.new`'s.
fn new_document_spec(parsed: &Parsed) -> Result<NewDocument, &'static str> {
    let profile = DocumentProfile::parse(parsed.profile.as_deref().unwrap_or_default())?;
    let size = match parsed.size.as_deref() {
        None => None,
        Some(text) => {
            let (w, h) = text.split_once('x').ok_or("size_invalid")?;
            Some((w.parse::<f64>().map_err(|_| "size_invalid")?, h.parse::<f64>().map_err(|_| "size_invalid")?))
        }
    };
    let mut spec = NewDocument::new(profile, size);
    if let Some(unit) = parsed.unit.as_deref() {
        spec.unit = document_new::parse_unit(unit)?;
    }
    if let Some(mode) = parsed.colour_mode.as_deref() {
        spec.colour_mode = document_new::parse_colour_mode(mode)?;
    }
    if let Some(bits) = parsed.bits.as_deref() {
        spec.bits_per_channel = bits.parse().map_err(|_| "bit_depth_invalid")?;
    }
    spec.artboard_name.clone_from(&parsed.name);
    spec.validate()?;
    Ok(spec)
}

/// `new OUT --profile P [--size WxH] [--unit U] [--colour-mode M] [--bits N] [--name NAME] --actor ID --session ID [--overwrite]`
/// (lane SMB-DOC-NEW-1): a blank document written to OUT, attributed to the caller. An existing file is
/// replaced only with `--overwrite`. `--owner` and `--access-space` default to the actor, a stated limit:
/// nothing here proves a grant.
fn execute_new(harness: &Harness, parsed: &Parsed, output: &Path) -> CliOutput {
    let fail = |code: &str| out(1, &json!({"schema":crate::SCHEMA,"command":"new","ok":false,"verdict":"fail","error":code}));
    let spec = match new_document_spec(parsed) {
        Ok(spec) => spec,
        Err(code) => return fail(code),
    };
    if !parsed.overwrite && output.exists() {
        return fail("overwrite_required");
    }
    let (Some(actor), Some(session)) = (parsed.actor.as_deref(), parsed.session.as_deref()) else {
        return fail("actor_invalid");
    };
    let owner = parsed.owner.as_deref().unwrap_or(actor);
    let space = parsed.access_space.as_deref().unwrap_or(actor);
    let (Ok(actor), Ok(client_session)) = (ActorContext::new(actor, actor, owner, owner, space, session), ClientSessionId::parse(session)) else {
        return fail("actor_invalid");
    };
    let cancel = CancellationToken::default();
    if parsed.cancel {
        cancel.cancel();
    }
    let mut run = harness.run(RunContext::new(actor, client_session, Arc::new(TransientCorrelation::new())), &cancel);
    // save_new refuses a file that appeared after the check above (SMB-SESSION-WRITE-SAFETY-1).
    if run.new_document(&spec) {
        if parsed.overwrite {
            run.save_replacing(output);
        } else {
            run.save_new(output);
        }
    }
    let report = run.finish("new");
    let exit = i32::from(report["verdict"] != "pass");
    out(exit, &report)
}

#[cfg(not(feature = "viewer"))]
fn execute_export(_: &Path, _: &Path, _: ExportChoice, _: bool) -> CliOutput {
    out(1, &json!({"schema":crate::SCHEMA,"command":"export","ok":false,"verdict":"fail","error":"feature_unavailable","detail":{"feature":"viewer"}}))
}

/// `export-sequence PACKAGE --sequence ID --preset ID [--in T --out T] --output OUT [--overwrite] [--media FILE]...
/// [--audio FILE]... [--width W --height H] [--json]` (lane SMB-PR-SEQ-EXPORT-UI-1; `--audio`: R44 F-R44-2).
#[cfg_attr(not(feature = "media"), allow(dead_code))]
struct SequenceExport {
    sequence: String,
    preset: String,
    in_tick: Option<u64>,
    out_tick: Option<u64>,
    output: PathBuf,
    overwrite: bool,
    media: Vec<PathBuf>,
    audio: Vec<PathBuf>,
    width: u32,
    height: u32,
}

/// Total bytes of all `--media` and `--audio` files one `export-sequence` reads into memory, checked from the file
/// sizes before any file is read (R44 F-R44-15; Studio reading: the in-memory limit of ONE media item,
/// `view::media::MAX_MEDIA_BYTES`, 2 GiB, also bounds the sum, so N files never hold N x 2 GiB). Over it:
/// `media_too_large` (stage `media` or `audio`, with `total_limit`).
pub const MAX_EXPORT_INPUT_BYTES: u64 = 2_147_483_648;

/// Most `--audio` files one `export-sequence` takes (R46 F-R46-7, lane SMB-R46-FOLLOWUPS-1): checked before any
/// file is read. Over it: `audio_too_many` (stage `audio`, with `limit`).
pub const MAX_EXPORT_AUDIO_FILES: usize = 16;

/// Total planar f32 bytes (frames x channels x 4) all `--audio` decodes of one `export-sequence` may hold (R46
/// F-R46-7): one stereo file at the viewer import's own frame bound (`ImportLimits::max_frames`, 3 h at 48 kHz),
/// 518 400 000 x 2 x 4. Every decode gets the remainder as reel's sample budget (`decode_audio_file_within`, R47
/// F-R47-1: kept frames x channels checked per decoded block before it is kept, so one decode never holds more
/// than the remainder, whatever its channel count) and is charged frames x channels x 4 before it is kept. Over
/// it: `audio_too_large` (stage `audio`, with `decoded_limit`).
pub const MAX_EXPORT_AUDIO_DECODED_BYTES: u64 = 4_147_200_000;

/// The `--audio` files of an `export-sequence` as the export's sound port (R44 F-R44-2): each file decoded by
/// reel's audio decoder (`hsk_studio_reel::decode_audio_file`, as the viewer's audio import) and keyed as the clip
/// source `sha256:<hex>` of its bytes, exactly as `Viewer::bind_program_media` keys video. Port adapter only: no
/// codec here.
#[cfg(feature = "media")]
struct CliAudio(Vec<(hsk_studio_folio::ClipSource, hsk_studio_accord::Ticks, Vec<Vec<f32>>)>);
#[cfg(feature = "media")]
impl hsk_studio_pulse::AudioSources for CliAudio {
    fn audio(&self, source: &hsk_studio_folio::ClipSource) -> Option<&[Vec<f32>]> {
        self.0.iter().find(|(s, _, _)| s == source).map(|(_, _, p)| p.as_slice())
    }
}
#[cfg(feature = "media")]
impl hsk_studio_pulse::SourceExtents for CliAudio {
    fn extent(&self, source: &hsk_studio_folio::ClipSource) -> Option<hsk_studio_accord::Ticks> {
        self.0.iter().find(|(s, _, _)| s == source).map(|(_, t, _)| *t)
    }
}

/// A typed refusal of [`cli_audio`]: error code and detail JSON.
#[cfg(feature = "media")]
type AudioRefusal = (String, Value);

/// Decodes the `--audio` files (bytes already read) into one port at their shared rate; `None` without files.
/// Refusals (stage `audio`): `audio_decode` (reel's message), `audio_empty`, `audio_rate_mismatch` (files at
/// different rates: this path has no resampler), `audio_too_large` (the decoded total over
/// [`MAX_EXPORT_AUDIO_DECODED_BYTES`]).
#[cfg(feature = "media")]
fn cli_audio(files: Vec<(PathBuf, Vec<u8>)>, cancel: &CancellationToken) -> Result<Option<(CliAudio, u32)>, AudioRefusal> {
    cli_audio_within(files, MAX_EXPORT_AUDIO_DECODED_BYTES, cancel)
}

/// [`cli_audio`] with the decoded-bytes budget `budget` (frames x channels x 4 over all files, R46 F-R46-7).
#[cfg(feature = "media")]
fn cli_audio_within(files: Vec<(PathBuf, Vec<u8>)>, budget: u64, cancel: &CancellationToken) -> Result<Option<(CliAudio, u32)>, AudioRefusal> {
    let limits = crate::view::audio_import::ImportLimits::default();
    let decode_fail = |name: &str, message: String| ("audio_decode".to_string(), json!({"stage":"audio","path":name,"message":message}));
    let too_large = |name: &str| ("audio_too_large".to_string(), json!({"stage":"audio","path":name,"decoded_limit":budget}));
    let mut port = Vec::with_capacity(files.len());
    let mut rate: Option<u32> = None;
    let mut charged = 0u64;
    for (path, bytes) in files {
        let name = path.to_string_lossy().into_owned();
        let digest = hsk_studio_reel::full_digest(&mut std::io::Cursor::new(&bytes[..]), 1 << 20, cancel).map_err(|e| decode_fail(&name, e.to_string()))?;
        // The remainder in 4-byte samples is reel's sample budget (R47 F-R47-1: frames x channels, checked
        // per block before it is kept, so one decode never holds more than the remainder) and, in mono
        // frames, its frame limit.
        let remaining = budget.saturating_sub(charged);
        let sample_limit = remaining.checked_div(4).unwrap_or(0);
        let frame_limit = limits.max_frames.min(sample_limit);
        let decoded = hsk_studio_reel::audio::decode_audio_file_within(&mut std::io::Cursor::new(&bytes[..]), &hsk_studio_reel::Limits::default(), frame_limit, sample_limit, cancel)
            .map_err(|e| match e {
                hsk_studio_reel::ReelError::LimitExceeded { what: "audio-sample-budget" } => too_large(&name),
                hsk_studio_reel::ReelError::LimitExceeded { what: "audio-frame-budget" } if frame_limit < limits.max_frames => too_large(&name),
                e => decode_fail(&name, e.to_string()),
            })?;
        let frames = u64::try_from(decoded.frames()).map_err(|_| decode_fail(&name, "frame count".into()))?;
        if frames == 0 || decoded.channels == 0 {
            return Err(("audio_empty".into(), json!({"stage":"audio","path":name})));
        }
        let cost = frames.checked_mul(u64::from(decoded.channels)).and_then(|n| n.checked_mul(4)).ok_or_else(|| too_large(&name))?;
        if cost > remaining {
            return Err(too_large(&name));
        }
        charged = charged.saturating_add(cost);
        match rate {
            Some(r) if r != decoded.sample_rate => {
                return Err(("audio_rate_mismatch".into(), json!({"stage":"audio","path":name,"rate":decoded.sample_rate,"expected":r})));
            }
            _ => rate = Some(decoded.sample_rate),
        }
        let extent = hsk_studio_pulse::ticks_from_samples(frames, decoded.sample_rate).map_err(|e| decode_fail(&name, format!("{e:?}")))?;
        let hex = hsk_studio_reel::hex(&digest);
        let source = hsk_studio_folio::ClipSource::Media {
            artifact_manifest_id: format!("sha256:{hex}"),
            content_digest: hsk_studio_folio::ContentDigest { algorithm: "sha256".into(), digest: hex },
            asset_id: None,
        };
        port.push((source, extent, decoded.planar()));
    }
    Ok(rate.map(|r| (CliAudio(port), r)))
}

/// Opens the package headlessly like the viewer, binds every `--media` file to the program monitor through
/// reel's decoders (`Viewer::bind_program_media`: clip sources `sha256:<hex>`) and every `--audio` file as the
/// export's sound port (`Viewer::set_export_audio`, [`cli_audio`]), and runs `Viewer::export_sequence` (the window's
/// Export Media runs the same method): same refusals, same result JSON (`export.receipt` is reel's receipt). Exit 0
/// only when the receipt's outcome is `complete`. A relative OUT is relative to the current directory. Before any
/// file is read (R44 F-R44-15): an `--out` past the sequence end (its duration rounded up to a whole frame) is
/// `export_range` (stage `range`), more than [`MAX_EXPORT_AUDIO_FILES`] `--audio` files are `audio_too_many`, the
/// summed `--media` and `--audio` sizes are checked against [`MAX_EXPORT_INPUT_BYTES`] (an audio file over the
/// viewer import's `max_file_bytes`, 1 GiB, is `media_too_large` with `limit`), and an OUT that cannot be made
/// absolute is `output_unresolved` (stage `output`); the decodes share [`MAX_EXPORT_AUDIO_DECODED_BYTES`].
/// Tests: `tests/cli_export_sequence.rs`.
#[cfg(feature = "media")]
fn execute_export_sequence(package: &Path, a: &SequenceExport) -> CliOutput {
    use crate::view::{Viewer, render::Prefer, timeline::ExportSequenceRequest};
    let fail = |error: &str, detail: Value| out(1, &json!({"schema":crate::SCHEMA,"command":"export-sequence","ok":false,"verdict":"fail","error":error,"detail":detail}));
    let mut viewer = Viewer::new(Prefer::Cpu);
    if let Err(message) = viewer.open(package) {
        return fail("open_failed", json!({"stage":"open","message":message}));
    }
    // --out past the sequence end: refused before any media is read.
    if let Some(out_tick) = a.out_tick
        && let Some(sequence) = viewer.run().snapshot().and_then(|s| s.document().sequences.iter().find(|q| q.sequence_id == a.sequence))
    {
        let tpf = sequence.frame_rate.ticks_per_frame.max(1);
        let end = sequence.duration.value().div_ceil(tpf).saturating_mul(tpf);
        if out_tick > end {
            return fail("export_range", json!({"stage":"range","out_tick":out_tick,"sequence_end":end}));
        }
    }
    let output = match std::path::absolute(&a.output) {
        Ok(p) => p,
        Err(e) => return fail("output_unresolved", json!({"stage":"output","path":a.output.to_string_lossy(),"message":e.to_string()})),
    };
    if let Err(o) = bind_cli_media(&mut viewer, "export-sequence", &a.sequence, &a.media, &a.audio, a.width, a.height) {
        return o;
    }
    let mut request = ExportSequenceRequest::new(&a.preset, output);
    request.in_tick = a.in_tick;
    request.out_tick = a.out_tick;
    request.width = a.width;
    request.height = a.height;
    request.overwrite = a.overwrite;
    match viewer.export_sequence(&a.sequence, request) {
        Ok(export) => {
            let ok = export["receipt"]["outcome"] == "complete";
            out(i32::from(!ok), &json!({"schema":crate::SCHEMA,"command":"export-sequence","ok":ok,"verdict":if ok { "pass" } else { "fail" },"export":export}))
        }
        Err(e) if e.code == "audio_sources_missing" => fail(e.code, json!({"stage":"export","message":e.detail,"hint":"pass the clip's sound file with --audio FILE"})),
        Err(e) => fail(e.code, json!({"stage":"export","message":e.detail})),
    }
}

/// Reads and binds the `--media` and `--audio` files of `export-sequence` and `deliver` (lane SMB-DELIVERY-QUEUE-1:
/// one implementation, `export-sequence`'s order and refusals): the audio count, every size before any read, the
/// reads, the media on the program monitor of `sequence` at `width` x `height`, the audio as the sound port.
#[cfg(feature = "media")]
#[allow(clippy::too_many_arguments)]
fn bind_cli_media(viewer: &mut crate::view::Viewer, command: &str, sequence: &str, media: &[PathBuf], audio: &[PathBuf], width: u32, height: u32) -> Result<(), CliOutput> {
    let fail = |error: &str, detail: Value| out(1, &json!({"schema":crate::SCHEMA,"command":command,"ok":false,"verdict":"fail","error":error,"detail":detail}));
    if audio.len() > MAX_EXPORT_AUDIO_FILES {
        return Err(fail("audio_too_many", json!({"stage":"audio","count":audio.len(),"limit":MAX_EXPORT_AUDIO_FILES})));
    }
    // Sizes first, every file, before reading any (the total bound and the per-item limit: reel's for media, the
    // viewer audio import's `max_file_bytes` for audio, R46 F-R46-7).
    let audio_file_bytes = crate::view::audio_import::ImportLimits::default().max_file_bytes;
    let mut total = 0u64;
    for (path, stage) in media.iter().map(|p| (p, "media")).chain(audio.iter().map(|p| (p, "audio"))) {
        let item_limit = if stage == "audio" { audio_file_bytes } else { crate::view::media::MAX_MEDIA_BYTES as u64 };
        match std::fs::metadata(path) {
            Ok(m) if m.len() <= item_limit => {
                total = total.saturating_add(m.len());
                if total > MAX_EXPORT_INPUT_BYTES {
                    return Err(fail("media_too_large", json!({"stage":stage,"path":path.to_string_lossy(),"total_limit":MAX_EXPORT_INPUT_BYTES})));
                }
            }
            Ok(_) => return Err(fail("media_too_large", json!({"stage":stage,"path":path.to_string_lossy(),"limit":item_limit}))),
            Err(_) => return Err(fail("media_unreadable", json!({"stage":stage,"path":path.to_string_lossy()}))),
        }
    }
    let read = |path: &PathBuf, stage: &str| std::fs::read(path).map_err(|_| fail("media_unreadable", json!({"stage":stage,"path":path.to_string_lossy()})));
    let mut files = Vec::with_capacity(media.len());
    for path in media {
        match read(path, "media") {
            Ok(b) => files.push(b),
            Err(o) => return Err(o),
        }
    }
    let mut sounds = Vec::with_capacity(audio.len());
    for path in audio {
        match read(path, "audio") {
            Ok(b) => sounds.push((path.clone(), b)),
            Err(o) => return Err(o),
        }
    }
    if !files.is_empty()
        && let Err(e) = viewer.bind_program_media(sequence, files, width, height)
    {
        return Err(fail(e.code, json!({"stage":"media","message":e.detail})));
    }
    match cli_audio(sounds, &CancellationToken::default()) {
        Ok(Some((port, rate))) => {
            let port = std::sync::Arc::new(port);
            let extents: std::sync::Arc<dyn hsk_studio_pulse::SourceExtents + Send + Sync> = port.clone();
            if let Err(message) = viewer.set_export_audio(SharedCliAudio(port), extents, rate) {
                return Err(fail("audio_port", json!({"stage":"audio","message":message})));
            }
        }
        Ok(None) => {}
        Err((code, detail)) => return Err(fail(&code, detail)),
    }
    Ok(())
}

/// [`CliAudio`] shared between the sound port and its extents.
#[cfg(feature = "media")]
struct SharedCliAudio(std::sync::Arc<CliAudio>);
#[cfg(feature = "media")]
impl hsk_studio_pulse::AudioSources for SharedCliAudio {
    fn audio(&self, source: &hsk_studio_folio::ClipSource) -> Option<&[Vec<f32>]> {
        self.0.audio(source)
    }
}

#[cfg(not(feature = "media"))]
fn execute_export_sequence(_: &Path, _: &SequenceExport) -> CliOutput {
    out(1, &json!({"schema":crate::SCHEMA,"command":"export-sequence","ok":false,"verdict":"fail","error":"feature_unavailable","detail":{"feature":"media"}}))
}

// Kept outside the export-sequence span (`cli_audio_within` .. `SharedCliAudio`) that tests/cli_export_sequence.rs
// scans for the export-sequence manual entry: item_not_json and media_without_sequence are deliver's codes, not
// export-sequence's.
/// `deliver PACKAGE --item JSON... [--media FILE]... [--audio FILE]... [--width W --height H]` (lane
/// SMB-DELIVERY-QUEUE-1; STU-VID-064, STU-IO-164): opens the package headlessly like the viewer, binds the media
/// and audio as `export-sequence` does (on the program monitor of the first sequence item's sequence), queues each
/// item through `Viewer::delivery_add` (the `delivery.add` row's fields as JSON) and runs `Viewer::delivery_run`.
/// Exit 0 only when every receipt is complete. Tests: `tests/delivery_queue.rs`.
#[cfg(feature = "media")]
fn execute_deliver(package: &Path, items: &[String], media: &[PathBuf], audio: &[PathBuf], width: u32, height: u32) -> CliOutput {
    use crate::view::{Viewer, render::Prefer};
    let fail = |error: &str, detail: Value| out(1, &json!({"schema":crate::SCHEMA,"command":"deliver","ok":false,"verdict":"fail","error":error,"detail":detail}));
    let mut viewer = Viewer::new(Prefer::Cpu);
    if let Err(message) = viewer.open(package) {
        return fail("open_failed", json!({"stage":"open","message":message}));
    }
    let mut parsed = Vec::with_capacity(items.len());
    for (n, text) in items.iter().enumerate() {
        match serde_json::from_str::<serde_json::Map<String, Value>>(text) {
            Ok(m) => parsed.push(m),
            Err(_) => return fail("item_not_json", json!({"stage":"items","item":n})),
        }
    }
    let first_sequence = parsed.iter().find(|m| m.get("kind").and_then(Value::as_str) == Some("sequence")).and_then(|m| m.get("sequence_id")).and_then(Value::as_str).map(str::to_owned);
    if !media.is_empty() && first_sequence.is_none() {
        return fail("media_without_sequence", json!({"stage":"media","message":"--media binds the program monitor of a sequence item's sequence"}));
    }
    if let Err(o) = bind_cli_media(&mut viewer, "deliver", first_sequence.as_deref().unwrap_or(""), media, audio, width, height) {
        return o;
    }
    for (n, m) in parsed.iter().enumerate() {
        if let Err(r) = viewer.run_command("delivery.add", m) {
            return fail(&r.code, json!({"stage":"items","item":n,"detail":r.detail}));
        }
    }
    match viewer.run_command("delivery.run", &serde_json::Map::new()) {
        Ok(run) => {
            let ok = run["receipts"].as_array().is_some_and(|r| r.iter().all(|r| r["outcome"] == "complete"));
            out(i32::from(!ok), &json!({"schema":crate::SCHEMA,"command":"deliver","ok":ok,"verdict":if ok { "pass" } else { "fail" },"receipts":run["receipts"],"counts":run["counts"]}))
        }
        Err(r) => fail(&r.code, json!({"stage":"run","detail":r.detail})),
    }
}

#[cfg(not(feature = "media"))]
fn execute_deliver(_: &Path, _: &[String], _: &[PathBuf], _: &[PathBuf], _: u32, _: u32) -> CliOutput {
    out(1, &json!({"schema":crate::SCHEMA,"command":"deliver","ok":false,"verdict":"fail","error":"feature_unavailable","detail":{"feature":"media"}}))
}

fn with_harness(command: &str, parsed: &Parsed, f: impl FnOnce(&Harness) -> CliOutput) -> CliOutput {
    match Harness::new(Selection { providers: parsed.providers.clone(), references: parsed.references }) {
        Ok(h) => f(&match &parsed.diag {
            Some(sink) => h.with_diag(sink.clone()),
            None => h,
        }),
        Err(e) => refused(command, &e),
    }
}

/// `health` (lane SMB-OBSERVE-DIAG-SINK-1): checks what it can check now, with a real write to the diag dir. The first
/// failed check, in the order of `checks`, is the typed exit (manual `output.exit_codes`).
fn health(parsed: &Parsed) -> CliOutput {
    with_harness("health", parsed, |h| {
        let descriptors = h.collect_descriptors();
        let mut failed = descriptors.is_err().then_some((diag_sink::HEALTH_EXIT_DESCRIPTOR_MISMATCH, "descriptor_mismatch"));
        let (diag_check, previous_runs) = match h.diag() {
            None => {
                failed = failed.or(Some((diag_sink::HEALTH_EXIT_DIAG_NOT_CONFIGURED, "diag_not_configured")));
                (json!({"id":"diag_sink","ok":false,"status":"not_configured"}), Value::Null)
            }
            Some(sink) => {
                sink.record_health();
                let state = sink.state();
                let ok = state.status == "active";
                if !ok {
                    failed = failed.or(Some((diag_sink::HEALTH_EXIT_DIAG_UNAVAILABLE, "diag_unavailable")));
                }
                (
                    json!({
                        "id": "diag_sink", "ok": ok, "status": state.status, "code": state.code, "dir": sink.dir().to_string_lossy(),
                        "lines_written": state.lines_written, "lines_dropped": state.lines_dropped, "write_failures": state.write_failures,
                        "rotations": state.rotations, "files_removed": state.files_removed, "remove_failures": state.remove_failures,
                    }),
                    diag_sink::survey(sink.dir(), Some(sink)).to_json(),
                )
            }
        };
        let (exit, error) = failed.map_or((0, None), |(exit, code)| (exit, Some(code)));
        out(
            exit,
            &json!({
                "schema": crate::SCHEMA,
                "command": "health",
                "ok": exit == 0,
                "verdict": if exit == 0 { "pass" } else { "fail" },
                "error": error,
                "checks": [
                    {"id": "descriptors", "ok": descriptors.is_ok(), "count": descriptors.as_ref().map_or(0, Vec::len)},
                    diag_check,
                ],
                "previous_runs": previous_runs,
                "not_proven": [
                    "ring_port (no standalone path binds one; the adapter is Handshake's, MT-36190)",
                    "ui_heartbeat, frame_time and cpu_rss counters (not built)",
                ],
            }),
        )
    })
}

fn help(parsed: &Parsed) -> CliOutput {
    with_harness("help", parsed, |h| {
        if parsed.json {
            out(0, &manual_json(h))
        } else {
            CliOutput { exit: 0, stdout: manual_text(h) }
        }
    })
}

/// Whether two paths name the same file (resolved when both exist, literal comparison otherwise).
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn execute(command: &str, harness: &Harness, parsed: &Parsed, package: &Path) -> CliOutput {
    // A verify that checks nothing would report a pass for nothing: refuse it before opening.
    if command == "verify" && parsed.expect_revision.is_none() && parsed.expect_names.is_empty() && parsed.expect_visible.is_empty() {
        return usage("verify needs at least one of --expect-revision, --expect-name, --expect-visible (a verify that checks nothing is refused)");
    }
    // The input package is replaced in place only on explicit request.
    if let Some(save) = &parsed.save
        && command == "edit"
        && same_file(save, package)
    {
        if !parsed.overwrite {
            return usage("--save names the input PACKAGE; pass --overwrite to replace it in place, or save to another path");
        }
        if parsed.expect_revision.is_none() {
            return usage("--save over the input PACKAGE needs --expect-revision N (`verify` or `open` prints the revision), or save to another path");
        }
    }
    let cancel = CancellationToken::default();
    if parsed.cancel {
        cancel.cancel();
    }
    let mut run = harness.run(asset_local_test_context(), &cancel);
    let opened = run.open_path(package);
    match command {
        "open" => {
            if opened {
                run.summary();
            }
        }
        "panel" => match &parsed.layer {
            None => return usage("panel needs --layer ID"),
            Some(layer) => {
                if opened {
                    run.panel(layer);
                }
            }
        },
        "verify" => {
            if opened {
                let mut expectations: Vec<(String, &'static str, Value)> = Vec::new();
                expectations.extend(parsed.expect_names.iter().map(|(l, n)| (l.clone(), "name", json!(n))));
                expectations.extend(parsed.expect_visible.iter().map(|(l, v)| (l.clone(), "visible", json!(v))));
                run.verify_live(parsed.expect_revision, expectations);
            }
        }
        _ => {
            if parsed.edits.is_empty() {
                return usage("edit needs at least one of --rename, --visible, --set");
            }
            if opened {
                run.summary();
                edit_flow(&mut run, parsed);
            }
        }
    }
    let report = run.finish(command);
    out(i32::from(report["ok"] != true), &report)
}

/// The one place a command line saves a package. With `overwrite`, [`crate::Run::save_to`]: the file this run opened is
/// compared and refused `destination_changed` or `destination_missing`; another file is replaced as asked. Without it,
/// nothing already at `path` is replaced (`destination_exists`). The refused record carries `detail.recovery`.
fn save_package(run: &mut crate::Run<'_>, path: &Path, overwrite: bool) -> bool {
    if overwrite { run.save_to(path) } else { run.save_new(path) }
}

fn edit_flow(run: &mut crate::Run<'_>, parsed: &Parsed) {
    // `--expect-revision N` names the revision the package was opened at, so the first edit carries it. An edit that
    // changes nothing keeps the revision, and nothing else moves this session between edits.
    for (index, edit) in parsed.edits.iter().enumerate() {
        let expect = if index == 0 { parsed.expect_revision } else { None };
        let ok = match edit {
            EditOp::Rename(layer, name) => run.rename(layer, name, expect),
            EditOp::Visible(layer, visible) => run.set_visible(layer, *visible, expect),
            EditOp::Set(layer, control, value) => run.panel_set(layer, control, value, expect),
        };
        if !ok {
            return;
        }
    }
    let reopened = match &parsed.save {
        Some(path) => save_package(run, path, parsed.overwrite) && run.reopen_path(path),
        None => match run.checkpoint() {
            Some(bytes) => run.reopen_bytes(&bytes),
            None => false,
        },
    };
    if reopened {
        run.verify_reopened();
    }
}

/// R46 F-R46-7 (lane SMB-R46-FOLLOWUPS-1): the `--audio` decodes of one export share one decoded budget.
#[cfg(all(test, feature = "media"))]
mod audio_budget_tests {
    use super::*;

    /// 16-bit PCM WAV at 48 kHz with `channels` channels and `frames` frames of a constant level.
    #[allow(clippy::arithmetic_side_effects)]
    fn wav(channels: u16, frames: u32) -> Vec<u8> {
        let align = u32::from(channels) * 2;
        let data_len = frames * align;
        let mut v = b"RIFF".to_vec();
        v.extend((36 + data_len).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend(16u32.to_le_bytes());
        v.extend(1u16.to_le_bytes());
        v.extend(channels.to_le_bytes());
        v.extend(48_000u32.to_le_bytes());
        v.extend((48_000 * align).to_le_bytes());
        v.extend((channels * 2).to_le_bytes());
        v.extend(16u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend(data_len.to_le_bytes());
        v.extend(std::iter::repeat_n(4096i16.to_le_bytes(), (frames * u32::from(channels)) as usize).flatten());
        v
    }
    fn file(name: &str, channels: u16, frames: u32) -> (PathBuf, Vec<u8>) {
        (PathBuf::from(name), wav(channels, frames))
    }
    fn refusal(files: Vec<(PathBuf, Vec<u8>)>, budget: u64) -> AudioRefusal {
        match cli_audio_within(files, budget, &CancellationToken::default()) {
            Ok(_) => panic!("not refused"),
            Err(r) => r,
        }
    }

    /// Stereo 1000 frames cost 8000 bytes. Within 12 000: one file decodes, a second is `audio_too_large` (the
    /// charge after the first leaves 4000); a file whose frame count alone exceeds the remainder in mono frames is
    /// refused by reel's frame limit before its buffer exists, mapped to the same refusal; exactly the budget fits.
    #[test]
    fn audio_decodes_share_one_decoded_budget() {
        let cancel = CancellationToken::default();
        let one = cli_audio_within(vec![file("a.wav", 2, 1000)], 12_000, &cancel).expect("fits").expect("a port");
        assert_eq!(one.1, 48_000);
        let r = refusal(vec![file("a.wav", 2, 1000), file("b.wav", 2, 1000)], 12_000);
        assert_eq!((r.0.as_str(), r.1["path"].as_str(), r.1["decoded_limit"].as_u64()), ("audio_too_large", Some("b.wav"), Some(12_000)));
        // 4000 left = 1000 mono frames: a 1001-frame mono file is over reel's frame limit
        let r = refusal(vec![file("a.wav", 2, 500), file("c.wav", 1, 1001)], 8000);
        assert_eq!((r.0.as_str(), r.1["path"].as_str()), ("audio_too_large", Some("c.wav")));
        // 600 stereo frames pass the frame limit (1000) but hold 1200 samples > 1000: reel's sample budget
        // refuses them before the block is kept (R47 F-R47-1)
        let r = refusal(vec![file("a.wav", 2, 500), file("d.wav", 2, 600)], 8000);
        assert_eq!((r.0.as_str(), r.1["path"].as_str()), ("audio_too_large", Some("d.wav")));
        // an 8-channel file of 200 frames (1600 samples) within a 1000-sample remainder: the same refusal
        let r = refusal(vec![file("a.wav", 2, 500), file("f.wav", 8, 200)], 8000);
        assert_eq!((r.0.as_str(), r.1["path"].as_str(), r.1["decoded_limit"].as_u64()), ("audio_too_large", Some("f.wav"), Some(8000)));
        assert!(cli_audio_within(vec![file("a.wav", 2, 500), file("e.wav", 2, 500)], 8000, &cancel).is_ok(), "exactly the budget");
        assert_eq!(Some(MAX_EXPORT_AUDIO_DECODED_BYTES), crate::view::audio_import::ImportLimits::default().max_frames.checked_mul(8), "stereo f32 at the import frame bound");
    }
}
