//! Win32 window drawn in the style of GoldSource-era VGUI menus:
//! olive panels, light text with khaki for the active tab and checked items,
//! 1px light/dark bevels, flat beveled buttons, Tahoma 13 px without smoothing.
//! The window draws its own caption, tabs, buttons, and scroll bars.

use crate::net;
use podcast_trim::config::Conf;
use podcast_trim::cutlist::{format_time, removed_seconds, Cut};
use podcast_trim::pipeline::{self, Env};
use podcast_trim::queue::{self, JobId, Queue};
use podcast_trim::server::{self, Shared, SharedRef};
use podcast_trim::store::{self, load_json_report, save_json, Library, Paths, Settings, State};
use podcast_trim::winstate::{self, WinState};
use podcast_trim::{artwork, cutlist, ffargs, prompt, refresh, rss, seen, silence, tools, transcript};
use std::cell::RefCell;
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    FillRect, GetDC, GetDeviceCaps, InvalidateRect, LineTo, MoveToEx, RedrawWindow, ReleaseDC,
    SelectObject, SetBkColor, SetBkMode, SetTextColor, UpdateWindow, DT_LEFT, DT_NOPREFIX,
    DT_SINGLELINE,
    DT_VCENTER, HBRUSH, HDC, HFONT, LOGPIXELSX, PAINTSTRUCT, PS_SOLID, RDW_ALLCHILDREN, RDW_ERASE,
    RDW_INVALIDATE, TRANSPARENT,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_SELECTED};
use windows::Win32::UI::WindowsAndMessaging::*;

// GoldSource VGUI-like palette (approximate, picked by eye).
const BG: u32 = rgb(76, 88, 68);
const FIELD: u32 = rgb(62, 70, 55);
const LIGHT: u32 = rgb(136, 145, 128);
const DARK: u32 = rgb(40, 46, 34);
const TEXT: u32 = rgb(216, 222, 211);
const TAN: u32 = rgb(196, 181, 80);
const DIM: u32 = rgb(117, 128, 111);
const SEL: u32 = rgb(149, 136, 49);
/// Scroll bar track and read-only ("disabled") field text, measured from the HLDS dialogs.
const TRACK: u32 = rgb(90, 106, 79);
const DISABLED_TEXT: u32 = rgb(149, 161, 141);
const BLACK: u32 = rgb(0, 0, 0);

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

const WM_REFRESH: u32 = WM_APP + 1;
/// A worker reported progress; repaint the bar and the status line.
const WM_PROGRESS: u32 = WM_APP + 2;
/// The model drop-down list was closed on item `wparam`.
const WM_MODEL_PICK: u32 = WM_APP + 3;
const DROP_ROW: i32 = 18;

// Control ids
const ID_SHOWS: i32 = 100;
const ID_EPS: i32 = 101;
const ID_URL: i32 = 102;
const ID_VIEW: i32 = 103;
const ID_REPLY: i32 = 104;
const ID_FEED: i32 = 105;
const ID_STATUS: i32 = 106;
const B_ADD: i32 = 200;
const B_REFRESH: i32 = 201;
const B_PROCESS: i32 = 202;
const B_PROMPT: i32 = 203;
const B_CHECK: i32 = 204;
const B_APPROVE: i32 = 205;
const B_REGEN: i32 = 206;
const B_EXPORT: i32 = 207;
const B_COPYFEED: i32 = 208;
const B_TAB_MAIN: i32 = 209;
const B_SAVE: i32 = 210;
const B_TAB_OPT: i32 = 211;
const B_MIN: i32 = 215;
const B_CLOSE: i32 = 216;
const B_CANCEL: i32 = 217;
const B_MAX: i32 = 218;
const ID_PROGRESS: i32 = 107;
const B_TOKEN: i32 = 212;
const OPT_BASE: i32 = 300;

const B_CHANNELS: i32 = 213;
const B_MODEL: i32 = 214;
const B_BULK: i32 = 219;
/// The small arrow beside Check for new; opens `REFRESH_MENU`.
const B_REFRESH_MORE: i32 = 220;
/// Options check box for `[episodes] queue-after-refresh`.
const B_AUTOQ: i32 = 221;
/// "Queue N NEW" in the Episode header; blank while nothing NEW is waiting.
const B_QNEW: i32 = 222;
/// Options check box for Settings.beep_on_cut.
const B_BEEP: i32 = 223;
/// Options check box for Settings.trim_silence.
const B_SILENCE: i32 = 224;

const REFRESH_MENU: [&str; 2] = ["Check for new", "Check for new + queue NEW"];
/// Right-click on the show list.
const SHOW_MENU: [&str; 2] = ["Queue NEW in this show", "Check for new + queue NEW"];
/// Width of the two menus above, wide enough for "Check for new + queue NEW".
const QUEUE_MENU_W: i32 = 190;
/// Options rows for the NEW rule and the bulk prompt size (configuration.conf).
const OPT_NEW_ON_ADD: i32 = 320;
const OPT_BULK_SIZE: i32 = 321;
/// Options multiline edit with the AI prompt instructions.
const ID_PROMPT: i32 = 322;
/// Options button that puts the built-in AI prompt instructions back.
const B_PROMPT_DEFAULT: i32 = 225;

/// Right-click menu on the episode list, in order.
const SEEN_MENU: [&str; 4] = [
    "Mark as seen",
    "Mark as unseen",
    "Mark older as seen",
    "Mark older as unseen",
];

mod picker;

/// Edit rows on the Options page; row 0 is the model picker button.
const OPTION_LABELS: [&str; 7] = [
    "CPU threads",
    "Language",
    "Listen address",
    "Port",
    "PC address for phone",
    "Opus bitrate (kbps)",
    "Export folder",
];

struct Ui {
    hwnd: HWND,
    shared: SharedRef,
    font: HFONT,
    brush_field: HBRUSH,
    brush_bg: HBRUSH,
    dpi: i32,
    ctl: HashMap<i32, HWND>,
    show_ids: Vec<u32>,
    ep_guids: Vec<String>,
    /// Cuts that passed validation, waiting for approval: (show, guid, cuts).
    pending: Option<(u32, String, Vec<Cut>)>,
    busy: bool,
    page: u8,
    /// Load in-progress jobs as-is and draw a fake progress state (screenshots).
    queue_preview: bool,
    token_on: bool,
    /// Options check box state for `[episodes] queue-after-refresh`.
    autoq_on: bool,
    /// Options check box state for skip beeps at each cut.
    beep_on: bool,
    /// Options check box state for Settings.trim_silence.
    trim_on: bool,
    channels: store::Channels,
    models: Vec<String>,
    model: String,
    server_addr: String,
    /// Bevelled frames: (rect, page, raised).
    frames: Vec<(RECT, u8, bool)>,
    labels: Vec<(RECT, String, u8, LabelKind)>,
    /// Every top-level child and the page it belongs to.
    pages: Vec<(HWND, u8)>,
    icon: HICON,
    /// How the next created element follows a resize (see `Anchor`).
    anchor: Anchor,
    items: Vec<Placed>,
    feed_frame: usize,
    /// Companion tools missing from the exe folder, as a full message.
    missing: String,
    /// Detected LAN address, used when "PC address for phone" is blank.
    lan: Option<std::net::Ipv4Addr>,
}

/// How an element follows the window size: fractions of the extra width
/// added to its left and right edge, and of the extra height added to its top
/// and bottom edge.
#[derive(Clone, Copy)]
struct Anchor(f32, f32, f32, f32);

const FIXED: Anchor = Anchor(0.0, 0.0, 0.0, 0.0);

/// An element, its base rect, and its anchor.
type Placed = (Item, (i32, i32, i32, i32), Anchor);

/// Something `layout` moves: base rect (96-DPI pixels at 900x600) and anchor.
enum Item {
    Win(HWND),
    Frame(usize),
    Label(usize),
    Boxed {
        clip: HWND,
        ctl: HWND,
        sb: HWND,
        frame: usize,
        header: Option<usize>,
        pad: i32,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum LabelKind {
    Plain,
    Header,
}

static BRUSH_BG: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static BRUSH_FIELD: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static STATUS: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static FONT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

fn font() -> HFONT {
    HFONT(FONT.load(std::sync::atomic::Ordering::Relaxed) as _)
}

static DPI: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(96);
static FEED: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static MAIN: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
/// Progress of the running job in 1/1000, and what it is doing.
static PROGRESS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static STAGE: Mutex<String> = Mutex::new(String::new());
/// After Check for new + queue NEW, ask on the UI thread if the batch is large.
static AUTOQUEUE_ASK: Mutex<Option<Option<u32>>> = Mutex::new(None);
static CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The external program the worker is waiting on, so Cancel can stop it.
static CHILD: Mutex<Option<std::process::Child>> = Mutex::new(None);

const CANCELLED: &str = "Cancelled.";

fn cancelled() -> bool {
    CANCEL.load(std::sync::atomic::Ordering::SeqCst)
}

/// Stop the running job: set the flag (downloads check it per chunk) and
/// kill the child process, if any. The worker sees its pipes close and returns.
fn cancel_job() {
    CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(c) = CHILD.lock().unwrap().as_mut() {
        let _ = c.kill();
    }
}

fn set_progress(stage: &str, fraction: f64) {
    let v = (fraction.clamp(0.0, 1.0) * 1000.0).round() as i32;
    let old = PROGRESS.swap(v, std::sync::atomic::Ordering::Relaxed);
    let changed_stage = {
        let mut st = STAGE.lock().unwrap();
        if *st != stage {
            *st = stage.to_string();
            true
        } else {
            false
        }
    };
    if old != v || changed_stage {
        unsafe {
            let h = HWND(MAIN.load(std::sync::atomic::Ordering::Relaxed) as _);
            let _ = PostMessageW(h, WM_PROGRESS, WPARAM(0), LPARAM(0));
        }
    }
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    // try_borrow: Win32 re-enters wndproc while a handler holds the state.
    UI.with(|u| u.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn get_text(h: HWND) -> String {
    unsafe {
        let n = GetWindowTextLengthW(h);
        let mut buf = vec![0u16; n as usize + 1];
        let got = GetWindowTextW(h, &mut buf);
        String::from_utf16_lossy(&buf[..got as usize])
    }
}

fn set_text(h: HWND, s: &str) {
    let crlf = s.replace("\r\n", "\n").replace('\n', "\r\n");
    let w = wide(&crlf);
    unsafe {
        let _ = SetWindowTextW(h, PCWSTR(w.as_ptr()));
    }
}

fn copy_to_clipboard(hwnd: HWND, s: &str) -> bool {
    let w = wide(&s.replace("\r\n", "\n").replace('\n', "\r\n"));
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) else {
            let _ = CloseClipboard();
            return false;
        };
        let p = GlobalLock(mem) as *mut u16;
        std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
        let _ = GlobalUnlock(mem);
        let ok = SetClipboardData(13, HANDLE(mem.0)).is_ok(); // CF_UNICODETEXT
        let _ = CloseClipboard();
        ok
    }
}

/// Real process and network access.
struct SysEnv;

impl Env for SysEnv {
    fn fetch(&self, url: &str, dest: &Path) -> Result<(), String> {
        if cancelled() {
            return Err(CANCELLED.into());
        }
        set_progress("Downloading", 0.0);
        net::download(url, dest, &mut |got, total| {
            match total {
                Some(t) => set_progress("Downloading", got as f64 / t as f64),
                None => set_progress(&format!("Downloading ({} MB)", got >> 20), 0.0),
            }
            !cancelled()
        })
    }
    fn run(&self, program: &str, args: &[String]) -> Result<String, String> {
        self.run_watch(program, args, &mut |_| {})
    }
    fn run_watch(
        &self,
        program: &str,
        args: &[String],
        line: &mut dyn FnMut(&str),
    ) -> Result<String, String> {
        use std::io::BufRead;
        use std::process::Stdio;
        if cancelled() {
            return Err(CANCELLED.into());
        }
        let mut child = std::process::Command::new(program)
            .args(args)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not start {program}: {e}. Check the path in Options."))?;
        let (tx, rx) = std::sync::mpsc::channel::<(bool, String)>();
        let pipes: [(bool, Box<dyn std::io::Read + Send>); 2] = [
            (true, Box::new(child.stdout.take().unwrap())),
            (false, Box::new(child.stderr.take().unwrap())),
        ];
        let readers: Vec<_> = pipes
            .into_iter()
            .map(|(is_out, pipe)| {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    for l in std::io::BufReader::new(pipe).split(b'\n') {
                        let Ok(l) = l else { break };
                        let l = String::from_utf8_lossy(&l)
                            .trim_end_matches('\r')
                            .to_string();
                        if tx.send((is_out, l)).is_err() {
                            break;
                        }
                    }
                })
            })
            .collect();
        drop(tx);
        *CHILD.lock().unwrap() = Some(child);
        // Cancel may have landed between the check above and storing the child.
        if cancelled() {
            if let Some(c) = CHILD.lock().unwrap().as_mut() {
                let _ = c.kill();
            }
        }
        let mut stdout = String::new();
        let mut tail: std::collections::VecDeque<String> = Default::default();
        for (is_out, l) in rx {
            line(&l);
            if is_out {
                stdout.push_str(&l);
                stdout.push('\n');
            } else if !l.trim().is_empty() && whisper_noise(&l).is_none() {
                tail.push_back(l);
                if tail.len() > 4 {
                    tail.pop_front();
                }
            }
        }
        for r in readers {
            let _ = r.join();
        }
        let status = CHILD.lock().unwrap().take().map(|mut c| c.wait());
        if cancelled() {
            return Err(CANCELLED.into());
        }
        match status {
            Some(Ok(st)) if st.success() => Ok(stdout),
            Some(Ok(_)) => Err(format!(
                "{program} failed: {}",
                tail.into_iter().collect::<Vec<_>>().join(" | ")
            )),
            Some(Err(e)) => Err(format!("{program}: {e}")),
            None => Err(CANCELLED.into()),
        }
    }
    fn progress(&self, stage: &str, fraction: f64) {
        set_progress(stage, fraction);
    }
}

/// Extend AI cuts with silences found on the original audio, if the
/// Options box is checked. Failures leave the AI ranges alone.
fn refine_cuts(
    ui: &Ui,
    settings: &Settings,
    paths: &Paths,
    show: u32,
    ep: &store::Episode,
    cuts: Vec<Cut>,
) -> (Vec<Cut>, Option<String>) {
    if !settings.trim_silence {
        return (cuts, None);
    }
    let file = paths.original(show, ep);
    if !file.is_file() {
        return (
            cuts,
            Some("Silence was not trimmed: the original file is missing.".into()),
        );
    }
    status(ui, "Detecting silence...");
    unsafe {
        if let Some(h) = ui.ctl.get(&ID_STATUS) {
            let _ = UpdateWindow(*h);
        }
        let _ = UpdateWindow(ui.hwnd);
    }
    match silence::refine(&SysEnv, &settings.ffmpeg, &file, ep.record.duration, cuts.clone())
    {
        Ok(out) => {
            let note = if silence::changed(&cuts, &out) {
                Some("Silence after cuts and at the start/end was also removed.".into())
            } else {
                None
            };
            (out, note)
        }
        Err(e) => (
            cuts,
            Some(format!(
                "Silence was not trimmed ({e}). The AI ranges were kept."
            )),
        ),
    }
}

/// whisper.cpp progress lines are not useful in an error message.
fn whisper_noise(l: &str) -> Option<f64> {
    podcast_trim::progress::whisper_percent(l)
}

fn scale(v: i32, dpi: i32) -> i32 {
    v * dpi / 96
}

/// Tahoma, 13 px, no smoothing: what the GoldSource VGUI dialogs use.
fn make_font(px: i32, bold: bool) -> HFONT {
    unsafe {
        CreateFontW(
            px.neg(),
            0,
            0,
            0,
            if bold { 700 } else { 400 },
            0,
            0,
            0,
            1,
            0,
            0,
            3,
            0,
            w!("Tahoma"),
        )
    }
}

trait Neg {
    fn neg(self) -> i32;
}
impl Neg for i32 {
    fn neg(self) -> i32 {
        -self
    }
}

pub fn run() -> i32 {
    podcast_trim::crash::trace_detail("data dir", &store::data_dir().display().to_string());
    let paths = Paths::new(store::data_dir());
    let _ = std::fs::create_dir_all(&paths.root);
    podcast_trim::crash::trace("data dir created");
    let (settings, settings_note) = if paths.settings().exists() {
        let (s, n) = load_json_report::<Settings>(&paths.settings());
        (s.migrate(), n)
    } else {
        (Settings::default(), None)
    };
    podcast_trim::crash::trace("settings loaded");
    let (mut lib, lib_note): (Library, Option<String>) = load_json_report(&paths.library());
    podcast_trim::crash::trace_detail(
        "library loaded",
        &format!(
            "{} shows, {} episodes",
            lib.shows.len(),
            lib.shows.iter().map(|s| s.episodes.len()).sum::<usize>()
        ),
    );
    // Clean up anything left behind by a delivery that couldn't delete at the time.
    for show in &lib.shows {
        for ep in &show.episodes {
            if ep.state == State::Delivered {
                let _ = std::fs::remove_file(paths.cleaned(show.id, ep));
            }
        }
    }
    lib.next_id = lib
        .next_id
        .max(lib.shows.iter().map(|s| s.id + 1).max().unwrap_or(1));
    let token_on = settings.require_token;
    let channels = settings.channels;
    let model = settings.whisper_model.clone();
    let mut conf = Conf::load(&tools::exe_dir(), &paths.root);
    podcast_trim::crash::trace("config loaded");
    if conf.folder("export").is_empty() && !settings.export_dir.trim().is_empty() {
        let _ = conf.set_folder("export", settings.export_dir.trim());
    }
    crate::sound::install(&conf, &tools::exe_dir());
    let upgrade_note = upgrade_seen(&mut lib, &paths, conf.new_on_add());
    let models = tools::model_names(&conf, &tools::exe_dir());
    let saved = WinState::from_conf(&conf);
    let autoq_on = conf.queue_after_refresh();
    let beep_on = settings.beep_on_cut;
    let trim_on = settings.trim_silence;
    let queue_preview = match std::env::var("PODCAST_TRIM_QUEUE_PREVIEW") {
        Ok(v) => matches!(v.to_ascii_lowercase().as_str(), "1" | "on" | "true"),
        Err(_) => false,
    };
    let (queue, queue_note) = if queue_preview {
        (Queue::load_as_saved(&paths.queue()), None)
    } else {
        Queue::load_report(&paths.queue())
    };
    let pending_on_start = queue.pending_count();
    podcast_trim::crash::trace_detail(
        "queue loaded",
        &format!("{pending_on_start} pending"),
    );
    let load_notes: Vec<String> = [settings_note, lib_note, queue_note]
        .into_iter()
        .flatten()
        .collect();
    let shared: SharedRef = Arc::new(Mutex::new(Shared {
        lib,
        conf,
        settings,
        paths,
        coverage: HashMap::new(),
        log: Vec::new(),
        queue,
    }));

    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: w!("PodcastTrimWindow"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(instance, PCWSTR(1 as _)).unwrap_or_default(),
            style: CS_HREDRAW | CS_VREDRAW,
            ..Default::default()
        };
        RegisterClassW(&class);
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(clip_proc),
            hInstance: instance,
            lpszClassName: w!("PodcastTrimClip"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(scroll_proc),
            hInstance: instance,
            lpszClassName: w!("PodcastTrimScroll"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(drop_proc),
            hInstance: instance,
            lpszClassName: w!("PodcastTrimDrop"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            style: CS_DROPSHADOW,
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(progress_proc),
            hInstance: instance,
            lpszClassName: w!("PodcastTrimProgress"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });
        let dc = GetDC(None);
        let dpi = GetDeviceCaps(dc, LOGPIXELSX).max(96);
        ReleaseDC(None, dc);
        DPI.store(dpi, std::sync::atomic::Ordering::Relaxed);
        let (w, h) = (scale(WIN_W, dpi), scale(WIN_H, dpi));
        // Borderless: the app draws its own VGUI-style caption and frame.
        // WS_THICKFRAME gives Windows' resizing and snapping; WM_NCCALCSIZE
        // takes the system frame away again.
        let style = WS_POPUP
            | WS_THICKFRAME
            | WS_SYSMENU
            | WS_MINIMIZEBOX
            | WS_MAXIMIZEBOX
            | WS_CLIPCHILDREN;
        let (place, maximized) = start_rect(saved, (w, h));
        *NORMAL.lock().unwrap() = place;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("PodcastTrimWindow"),
            w!("Podcast Trim"),
            style,
            place.0,
            place.1,
            place.2,
            place.3,
            None,
            None,
            instance,
            None,
        )
        .unwrap_or_default();
        if hwnd.0.is_null() {
            podcast_trim::crash::trace("CreateWindow failed");
            return 1;
        }
        podcast_trim::crash::trace_detail(
            "window created",
            &format!("{}x{} at {},{} maximized={maximized}", place.2, place.3, place.0, place.1),
        );
        MAIN.store(hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
        let ui = Ui {
            hwnd,
            shared: shared.clone(),
            font: make_font(scale(13, dpi), false),
            brush_field: CreateSolidBrush(COLORREF(FIELD)),
            brush_bg: CreateSolidBrush(COLORREF(BG)),
            dpi,
            ctl: HashMap::new(),
            show_ids: vec![],
            ep_guids: vec![],
            pending: None,
            busy: false,
            page: PAGE_MAIN,
            queue_preview,
            token_on,
            autoq_on,
            beep_on,
            trim_on,
            channels,
            models,
            model,
            server_addr: String::new(),
            frames: vec![],
            labels: vec![],
            pages: vec![],
            anchor: FIXED,
            items: vec![],
            feed_frame: usize::MAX,
            missing: String::new(),
            lan: store::lan_ipv4(),
            icon: LoadImageW(
                instance,
                PCWSTR(1 as _),
                IMAGE_ICON,
                16,
                16,
                LR_DEFAULTCOLOR,
            )
            .map(|h| HICON(h.0))
            .unwrap_or_default(),
        };
        BRUSH_BG.store(ui.brush_bg.0 as isize, std::sync::atomic::Ordering::Relaxed);
        BRUSH_FIELD.store(
            ui.brush_field.0 as isize,
            std::sync::atomic::Ordering::Relaxed,
        );
        FONT.store(ui.font.0 as isize, std::sync::atomic::Ordering::Relaxed);
        UI.with(|u| *u.borrow_mut() = Some(ui));
        podcast_trim::crash::trace("ui installed");
        build_controls(instance);
        podcast_trim::crash::trace("controls built");
        layout();
        podcast_trim::crash::trace("layout after controls");
        let hraw = hwnd.0 as isize;
        let notify: server::Notify = Arc::new(move || {
            let _ = PostMessageW(HWND(hraw as _), WM_REFRESH, WPARAM(0), LPARAM(0));
        });
        let started = server::start(shared.clone(), notify);
        with(|ui| match started {
            Ok(addr) => {
                ui.server_addr = addr.to_string();
                let conf = ui.shared.lock().unwrap().conf.clone();
                let miss = tools::missing(&conf, &tools::exe_dir());
                if miss.is_empty() {
                    status(ui, &format!("Feed server listening on {addr}."));
                } else {
                    ui.missing = tools::missing_message(&conf, &miss);
                    status(
                        ui,
                        &format!(
                            "Can't find {}. The list is in Details.",
                            store::plural(miss.len(), "helper file")
                        ),
                    );
                }
            }
            Err(e) => status(ui, &e),
        });
        let mut start_notes = load_notes;
        if let Some(note) = upgrade_note {
            with(|ui| ui.shared.lock().unwrap().note(note.clone()));
            start_notes.push(note);
        }
        podcast_trim::crash::trace("refresh lists");
        refresh_lists();
        podcast_trim::crash::trace("lists ready");
        if queue_preview {
            apply_queue_preview();
        } else if !start_notes.is_empty() {
            let mut line = start_notes.join(" ");
            if pending_on_start > 0 {
                line.push(' ');
                line.push_str(&format!(
                    "{} still in the queue.",
                    store::plural(pending_on_start, "episode")
                ));
            }
            with(|ui| status(ui, &line));
        } else if pending_on_start > 0 {
            with(|ui| {
                status(
                    ui,
                    &format!(
                        "{} still in the queue. Press Download + transcribe to continue.",
                        store::plural(pending_on_start, "episode")
                    ),
                )
            });
        }
        podcast_trim::crash::trace("ShowWindow");
        let _ = ShowWindow(hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOW });
        podcast_trim::crash::trace("entering message loop");
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if picker::current().is_some_and(|p| IsDialogMessageW(p, &msg).as_bool()) {
                continue;
            }
            if IsDialogMessageW(hwnd, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    0
}

/// One-time upgrade for shows added before 0.1.2: only the newest
/// `keep_new` episodes of each stay NEW. library.json is copied to
/// library-before-0.1.2.json first. Returns a message for the status line.
fn upgrade_seen(lib: &mut Library, paths: &Paths, keep_new: usize) -> Option<String> {
    if lib.shows.iter().all(|s| s.seen_rule_done) && lib.sent_seen_done {
        return None;
    }
    let mut after = lib.clone();
    let (shows, eps) = seen::migrate(&mut after, keep_new);
    let sent = seen::migrate_sent(&mut after);
    if eps + sent > 0 {
        let backup = paths.root.join("library-before-0.1.2.json");
        if !backup.exists() && std::fs::copy(paths.library(), &backup).is_err() {
            // Without a backup, leave the library as it is this time.
            return None;
        }
    }
    *lib = after;
    if save_json(&paths.library(), lib).is_err() || eps + sent == 0 {
        return None;
    }
    let mut parts = Vec::new();
    if eps > 0 {
        parts.push(format!(
            "Listed {} in {} as OLD (already seen); only the newest {} of each show stay NEW.",
            store::plural(eps, "older episode"),
            store::plural(shows, "show"),
            keep_new
        ));
    }
    if sent > 0 {
        let verb = if sent == 1 { "counts" } else { "count" };
        parts.push(format!("{} now {verb} as seen.", store::plural(sent, "sent episode")));
    }
    parts.push("Right-click an episode to change this.".into());
    Some(parts.join(" "))
}

/// The window's last restored (not maximized or minimized) screen rect.
static NORMAL: Mutex<winstate::Rect> = Mutex::new((0, 0, 0, 0));

/// Work area (left, top, right, bottom) of the monitor nearest `r`.
unsafe fn work_area(r: winstate::Rect) -> (i32, i32, i32, i32) {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    let rc = RECT {
        left: r.0,
        top: r.1,
        right: r.0 + r.2,
        bottom: r.1 + r.3,
    };
    let mon = MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(mon, &mut mi).as_bool() {
        let w = mi.rcWork;
        (w.left, w.top, w.right, w.bottom)
    } else {
        (
            0,
            0,
            GetSystemMetrics(SM_CXSCREEN),
            GetSystemMetrics(SM_CYSCREEN),
        )
    }
}

/// Monitor and work-area rects of the screen that contains `hwnd`.
unsafe fn monitor_work(hwnd: HWND) -> Option<(RECT, RECT)> {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(mon, &mut mi).as_bool() {
        Some((mi.rcMonitor, mi.rcWork))
    } else {
        None
    }
}

/// The resize-frame thickness Windows hangs off a maximized window, in
/// (horizontal, vertical) pixels.
fn frame_border() -> (i32, i32) {
    unsafe {
        let pad = GetSystemMetrics(SM_CXPADDEDBORDER);
        (
            GetSystemMetrics(SM_CXSIZEFRAME) + pad,
            GetSystemMetrics(SM_CYSIZEFRAME) + pad,
        )
    }
}

/// Where the window opens: the saved place moved fully onto the nearest
/// monitor, or centred on the main monitor at the design size.
unsafe fn start_rect(saved: Option<WinState>, min: (i32, i32)) -> (winstate::Rect, bool) {
    match saved {
        Some(s) => (winstate::fit(s.rect, work_area(s.rect), min), s.maximized),
        None => (winstate::centred(min, work_area((0, 0, 1, 1))), false),
    }
}

/// Remember the window's place in configuration.conf's `[window]` section.
fn save_window_state(hwnd: HWND) {
    let maximized = unsafe { IsZoomed(hwnd).as_bool() };
    let rect = *NORMAL.lock().unwrap();
    if rect.2 <= 0 || rect.3 <= 0 {
        return;
    }
    if let Some(shared) = with(|ui| ui.shared.clone()) {
        let mut sh = shared.lock().unwrap();
        let _ = sh
            .conf
            .update_and_save(|c| WinState { rect, maximized }.to_conf(c));
    }
}

fn status(ui: &Ui, msg: &str) {
    if let Some(h) = ui.ctl.get(&ID_STATUS) {
        set_text(*h, msg);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn child(
    ui: &mut Ui,
    instance: HINSTANCE,
    parent: HWND,
    class: PCWSTR,
    text: &str,
    style: u32,
    id: i32,
    page: u8,
    r: (i32, i32, i32, i32),
) -> HWND {
    let d = ui.dpi;
    let t = wide(text);
    let h = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        PCWSTR(t.as_ptr()),
        WINDOW_STYLE(style) | WS_CHILD | WS_VISIBLE,
        scale(r.0, d),
        scale(r.1, d),
        scale(r.2, d),
        scale(r.3, d),
        parent,
        HMENU(id as _),
        instance,
        None,
    )
    .unwrap_or_default();
    SendMessageW(h, WM_SETFONT, WPARAM(ui.font.0 as usize), LPARAM(1));
    ui.ctl.insert(id, h);
    ui.pages.push((h, page));
    if parent == ui.hwnd {
        ui.items.push((Item::Win(h), r, ui.anchor));
    }
    h
}

const BTN: u32 = BS_OWNERDRAW as u32 | WS_TABSTOP.0;
const EDIT: u32 = ES_AUTOHSCROLL as u32 | WS_TABSTOP.0;
const MEMO: u32 = ES_MULTILINE as u32
    | ES_AUTOVSCROLL as u32
    | ES_WANTRETURN as u32
    | WS_VSCROLL.0
    | WS_TABSTOP.0;
const LIST: u32 = LBS_NOTIFY as u32
    | LBS_OWNERDRAWFIXED as u32
    | LBS_HASSTRINGS as u32
    | LBS_NOINTEGRALHEIGHT as u32
    | LBS_DISABLENOSCROLL as u32
    | WS_VSCROLL.0
    | WS_TABSTOP.0;
const LIST_MULTI: u32 = LIST | LBS_EXTENDEDSEL as u32;

const PAGE_ALL: u8 = 0;
const PAGE_MAIN: u8 = 1;
const PAGE_OPT: u8 = 2;

/// Window size in 96-DPI pixels.
const WIN_W: i32 = 900;
const WIN_H: i32 = 600;
const CAPTION_H: i32 = 26;
const SB_W: i32 = 17;

fn sr(ui: &Ui, x: i32, y: i32, w: i32, h: i32) -> RECT {
    let d = ui.dpi;
    RECT {
        left: scale(x, d),
        top: scale(y, d),
        right: scale(x + w, d),
        bottom: scale(y + h, d),
    }
}

/// A plain sunken field (single-line edit) with its frame.
fn field(
    ui: &mut Ui,
    instance: HINSTANCE,
    style: u32,
    id: i32,
    page: u8,
    r: (i32, i32, i32, i32),
) -> HWND {
    let fr = sr(ui, r.0, r.1, r.2, r.3);
    ui.frames.push((fr, page, false));
    ui.items
        .push((Item::Frame(ui.frames.len() - 1), r, ui.anchor));
    unsafe {
        child(
            ui,
            instance,
            ui.hwnd,
            w!("EDIT"),
            "",
            style,
            id,
            page,
            (r.0 + 4, r.1 + 3, r.2 - 6, r.3 - 5),
        )
    }
}

/// A sunken box holding a list or multi-line edit, an optional raised column
/// header, and a themed scroll bar. The control's own scroll bar is pushed
/// outside a clipping parent so only ours shows.
#[allow(clippy::too_many_arguments)]
fn boxed(
    ui: &mut Ui,
    instance: HINSTANCE,
    class: PCWSTR,
    style: u32,
    id: i32,
    page: u8,
    header: Option<&str>,
    r: (i32, i32, i32, i32),
) {
    let d = ui.dpi;
    let fr = sr(ui, r.0, r.1, r.2, r.3);
    ui.frames.push((fr, page, false));
    let frame = ui.frames.len() - 1;
    let (ix, iy, iw, ih) = (r.0 + 1, r.1 + 1, r.2 - 2, r.3 - 2);
    let hh = if header.is_some() { 20 } else { 0 };
    let header_at = header.map(|_| ui.labels.len());
    if let Some(h) = header {
        ui.labels.push((
            sr(ui, ix, iy, iw - SB_W, hh),
            h.to_string(),
            page,
            LabelKind::Header,
        ));
    }
    let pad = if class == w!("EDIT") { 3 } else { 0 };
    unsafe {
        let clip = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            w!("PodcastTrimClip"),
            None,
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
            scale(ix, d),
            scale(iy + hh, d),
            scale(iw - SB_W, d),
            scale(ih - hh, d),
            ui.hwnd,
            None,
            instance,
            None,
        )
        .unwrap_or_default();
        ui.pages.push((clip, page));
        let t = wide("");
        let ctl = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR(t.as_ptr()),
            WINDOW_STYLE(style) | WS_CHILD | WS_VISIBLE,
            scale(pad, d),
            scale(pad, d),
            scale(iw - SB_W - pad, d) + GetSystemMetrics(SM_CXVSCROLL),
            scale(ih - hh - pad, d),
            clip,
            HMENU(id as _),
            instance,
            None,
        )
        .unwrap_or_default();
        SendMessageW(ctl, WM_SETFONT, WPARAM(ui.font.0 as usize), LPARAM(1));
        ui.ctl.insert(id, ctl);
        let sb = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("PodcastTrimScroll"),
            None,
            WS_CHILD | WS_VISIBLE,
            scale(ix + iw - SB_W, d),
            scale(iy, d),
            scale(SB_W, d),
            scale(ih, d),
            ui.hwnd,
            None,
            instance,
            None,
        )
        .unwrap_or_default();
        SetWindowLongPtrW(sb, GWLP_USERDATA, ctl.0 as isize);
        SetTimer(sb, 1, 120, None);
        ui.pages.push((sb, page));
        let item = Item::Boxed {
            clip,
            ctl,
            sb,
            frame,
            header: header_at,
            pad,
        };
        ui.items.push((item, r, ui.anchor));
    }
}

/// Base rect moved by its anchor for a window `dx`/`dy` larger than 900x600.
fn anchored(r: (i32, i32, i32, i32), a: Anchor, dx: i32, dy: i32) -> (i32, i32, i32, i32) {
    winstate::anchored(r, (a.0, a.1, a.2, a.3), dx, dy)
}

/// Place everything for the current client size.
fn layout() {
    podcast_trim::crash::trace_first_layout();
    with(|ui| unsafe {
        let d = ui.dpi;
        let mut rc = RECT::default();
        let _ = GetClientRect(ui.hwnd, &mut rc);
        let (w, h) = (rc.right * 96 / d, rc.bottom * 96 / d);
        let (dx, dy) = ((w - WIN_W).max(0), (h - WIN_H).max(0));
        let place = |h: HWND, x: i32, y: i32, cw: i32, ch: i32| {
            let _ = SetWindowPos(
                h,
                None,
                scale(x, d),
                scale(y, d),
                scale(cw, d),
                scale(ch, d),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        };
        for i in 0..ui.items.len() {
            let (x, y, cw, ch) = anchored(ui.items[i].1, ui.items[i].2, dx, dy);
            match ui.items[i].0 {
                Item::Win(h) => place(h, x, y, cw, ch),
                Item::Frame(f) => ui.frames[f].0 = sr(ui, x, y, cw, ch),
                Item::Label(l) => ui.labels[l].0 = sr(ui, x, y, cw, ch),
                Item::Boxed {
                    clip,
                    ctl,
                    sb,
                    frame,
                    header,
                    pad,
                } => {
                    ui.frames[frame].0 = sr(ui, x, y, cw, ch);
                    let (ix, iy, iw, ih) = (x + 1, y + 1, cw - 2, ch - 2);
                    let hh = if header.is_some() { 20 } else { 0 };
                    if let Some(l) = header {
                        ui.labels[l].0 = sr(ui, ix, iy, iw - SB_W, hh);
                    }
                    place(clip, ix, iy + hh, iw - SB_W, ih - hh);
                    let _ = SetWindowPos(
                        ctl,
                        None,
                        scale(pad, d),
                        scale(pad, d),
                        scale(iw - SB_W - pad, d) + GetSystemMetrics(SM_CXVSCROLL),
                        scale(ih - hh - pad, d),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    place(sb, ix + iw - SB_W, iy, SB_W, ih);
                }
            }
        }
        let _ = RedrawWindow(
            ui.hwnd,
            None,
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
        );
    });
}

#[allow(clippy::too_many_arguments)]
fn button(ui: &mut Ui, instance: HINSTANCE, text: &str, id: i32, page: u8, x: i32, y: i32, w: i32) {
    unsafe {
        child(
            ui,
            instance,
            ui.hwnd,
            w!("BUTTON"),
            text,
            BTN,
            id,
            page,
            (x, y, w, 24),
        );
    }
}

fn label(ui: &mut Ui, text: &str, page: u8, x: i32, y: i32, w: i32) {
    let r = sr(ui, x, y, w, 16);
    ui.labels.push((r, text.into(), page, LabelKind::Plain));
    ui.items
        .push((Item::Label(ui.labels.len() - 1), (x, y, w, 16), ui.anchor));
}

fn build_controls(instance: HINSTANCE) {
    with(|ui| unsafe {
        let (l, e) = (w!("LISTBOX"), w!("EDIT"));
        let bt = w!("BUTTON");
        // Caption buttons and tabs
        ui.anchor = Anchor(1.0, 1.0, 0.0, 0.0);
        child(
            ui,
            instance,
            ui.hwnd,
            bt,
            "",
            BS_OWNERDRAW as u32,
            B_MIN,
            PAGE_ALL,
            (WIN_W - 70, 5, 18, 17),
        );
        child(
            ui,
            instance,
            ui.hwnd,
            bt,
            "",
            BS_OWNERDRAW as u32,
            B_MAX,
            PAGE_ALL,
            (WIN_W - 48, 5, 18, 17),
        );
        child(
            ui,
            instance,
            ui.hwnd,
            bt,
            "",
            BS_OWNERDRAW as u32,
            B_CLOSE,
            PAGE_ALL,
            (WIN_W - 26, 5, 18, 17),
        );
        ui.anchor = FIXED;
        child(
            ui,
            instance,
            ui.hwnd,
            bt,
            "Episodes",
            BS_OWNERDRAW as u32,
            B_TAB_MAIN,
            PAGE_ALL,
            (14, 32, 80, 21),
        );
        child(
            ui,
            instance,
            ui.hwnd,
            bt,
            "Options",
            BS_OWNERDRAW as u32,
            B_TAB_OPT,
            PAGE_ALL,
            (96, 32, 76, 21),
        );

        // Episodes page
        let m = PAGE_MAIN;
        ui.anchor = Anchor(0.0, 0.3, 0.0, 1.0);
        boxed(
            ui,
            instance,
            l,
            LIST,
            ID_SHOWS,
            m,
            Some("Show"),
            (24, 68, 264, 296),
        );
        ui.anchor = Anchor(0.0, 0.3, 1.0, 1.0);
        label(ui, "Show RSS link", m, 24, 374, 264);
        field(ui, instance, EDIT, ID_URL, m, (24, 392, 264, 22));
        ui.anchor = Anchor(0.0, 0.0, 1.0, 1.0);
        button(ui, instance, "Add show", B_ADD, m, 24, 422, 90);
        button(ui, instance, "Check for new", B_REFRESH, m, 120, 422, 92);
        child(ui, instance, ui.hwnd, w!("BUTTON"), "", BTN, B_REFRESH_MORE, m, (212, 422, 18, 24));

        ui.anchor = Anchor(0.3, 0.65, 0.0, 1.0);
        boxed(
            ui,
            instance,
            l,
            LIST_MULTI,
            ID_EPS,
            m,
            Some("Episode"),
            (300, 68, 296, 296),
        );
        // Inside the Episode header, right-aligned; blank when nothing is NEW.
        ui.anchor = Anchor(0.65, 0.65, 0.0, 0.0);
        child(ui, instance, ui.hwnd, w!("BUTTON"), "", BTN, B_QNEW, m, (470, 71, 108, 16));
        ui.anchor = Anchor(0.3, 0.3, 1.0, 1.0);
        button(
            ui,
            instance,
            "Download + transcribe",
            B_PROCESS,
            m,
            300,
            374,
            150,
        );
        button(ui, instance, "Copy AI prompt", B_PROMPT, m, 456, 374, 120);
        button(ui, instance, "Regenerate", B_REGEN, m, 300, 404, 90);
        button(ui, instance, "Export Opus...", B_EXPORT, m, 396, 404, 100);
        button(ui, instance, "Bulk prompt...", B_BULK, m, 502, 404, 94);

        ui.anchor = Anchor(0.65, 1.0, 0.0, 1.0);
        boxed(
            ui,
            instance,
            e,
            MEMO | ES_READONLY as u32,
            ID_VIEW,
            m,
            Some("Details"),
            (608, 68, 268, 196),
        );
        ui.anchor = Anchor(0.65, 1.0, 1.0, 1.0);
        label(ui, "Paste the AI's reply", m, 608, 274, 268);
        boxed(
            ui,
            instance,
            e,
            MEMO,
            ID_REPLY,
            m,
            None,
            (608, 292, 268, 72),
        );
        ui.anchor = Anchor(0.65, 0.65, 1.0, 1.0);
        button(ui, instance, "Check cuts", B_CHECK, m, 608, 374, 96);
        button(ui, instance, "Approve and cut", B_APPROVE, m, 710, 374, 120);

        ui.anchor = Anchor(0.0, 0.0, 1.0, 1.0);
        label(ui, "Feed link for your podcast app", m, 24, 458, 400);
        ui.anchor = Anchor(0.0, 1.0, 1.0, 1.0);
        // Read-only, drawn like the HLDS dialogs' disabled fields.
        field(
            ui,
            instance,
            EDIT | ES_READONLY as u32,
            ID_FEED,
            m,
            (24, 476, 730, 22),
        );
        ui.feed_frame = ui.frames.len() - 1;
        FEED.store(
            ui.ctl[&ID_FEED].0 as isize,
            std::sync::atomic::Ordering::Relaxed,
        );
        ui.anchor = Anchor(1.0, 1.0, 1.0, 1.0);
        button(ui, instance, "Copy feed link", B_COPYFEED, m, 766, 475, 110);
        // Status line, then the job's progress bar and Cancel, laid out like
        // the GoldSource "Loading..." dialog.
        ui.anchor = Anchor(0.0, 1.0, 1.0, 1.0);
        child(
            ui,
            instance,
            ui.hwnd,
            w!("STATIC"),
            "",
            0x0C | 0x80 | 0x4000, // SS_LEFTNOWORDWRAP | SS_NOPREFIX | SS_ENDELLIPSIS
            ID_STATUS,
            PAGE_ALL,
            (24, 516, 852, 16),
        );
        child(
            ui,
            instance,
            ui.hwnd,
            w!("PodcastTrimProgress"),
            "",
            0,
            ID_PROGRESS,
            PAGE_ALL,
            (24, 539, 730, 24),
        );
        ui.anchor = Anchor(1.0, 1.0, 1.0, 1.0);
        button(ui, instance, "Cancel", B_CANCEL, PAGE_ALL, 766, 539, 110);
        ui.anchor = FIXED;
        STATUS.store(
            ui.ctl[&ID_STATUS].0 as isize,
            std::sync::atomic::Ordering::Relaxed,
        );

        // Options page
        let o = PAGE_OPT;
        ui.anchor = FIXED;
        let (s, export_dir) = {
            let sh = ui.shared.lock().unwrap();
            (sh.settings.clone(), sh.conf.folder("export"))
        };
        label(ui, "Whisper model", o, 28, 76, 180);
        child(
            ui,
            instance,
            ui.hwnd,
            bt,
            "",
            BTN,
            B_MODEL,
            o,
            (220, 72, 330, 22),
        );
        let vals = [
            s.threads.to_string(),
            s.language,
            s.bind,
            s.port.to_string(),
            s.public_host,
            if s.bitrate_k == 0 {
                "Auto".to_string()
            } else {
                s.bitrate_k.to_string()
            },
            export_dir,
        ];
        for (i, v) in vals.iter().enumerate() {
            let y = 72 + (i as i32 + 1) * 26;
            label(ui, OPTION_LABELS[i], o, 28, y + 4, 180);
            let h = field(
                ui,
                instance,
                EDIT,
                OPT_BASE + i as i32,
                o,
                (220, y, 330, 22),
            );
            set_text(h, v);
        }
        child(
            ui,
            instance,
            ui.hwnd,
            bt,
            "Require feed token",
            BTN,
            B_TOKEN,
            o,
            (220, 332, 200, 20),
        );
        label(ui, "Channels", o, 28, 306, 180);
        child(
            ui,
            instance,
            ui.hwnd,
            bt,
            "",
            BTN,
            B_CHANNELS,
            o,
            (220, 302, 330, 22),
        );
        ui.anchor = Anchor(1.0, 1.0, 0.0, 0.0);
        button(ui, instance, "Save", B_SAVE, o, 796, 72, 80);
        // configuration.conf [episodes] new-on-add and [prompt] bulk-size.
        let (keep_new, bulk) = {
            let sh = ui.shared.lock().unwrap();
            (sh.conf.new_on_add(), sh.conf.bulk_size())
        };
        for (i, (text, id, v)) in [
            ("NEW on add", OPT_NEW_ON_ADD, keep_new),
            ("Bulk prompt size", OPT_BULK_SIZE, bulk),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 104 + i as i32 * 26;
            label(ui, text, o, 566, y + 4, 140);
            let h = field(ui, instance, EDIT, id, o, (816, y, 60, 22));
            set_text(h, &v.to_string());
        }
        child(ui, instance, ui.hwnd, w!("BUTTON"), "Queue NEW after Check for new", BTN, B_AUTOQ, o, (566, 156, 310, 20));
        child(ui, instance, ui.hwnd, w!("BUTTON"), "Beep at each cut", BTN, B_BEEP, o, (566, 178, 310, 20));
        child(ui, instance, ui.hwnd, w!("BUTTON"), "Trim silence after cuts and at start/end", BTN, B_SILENCE, o, (220, 354, 330, 20));
        // AI prompt instructions: editable, saved in settings.json, and put
        // back with Revert to default. The box grows with the window.
        ui.anchor = FIXED;
        label(
            ui,
            "AI prompt (instructions given to the AI; the episode details, reply format and transcript are added automatically)",
            o,
            28,
            384,
            700,
        );
        ui.anchor = Anchor(1.0, 1.0, 0.0, 0.0);
        button(ui, instance, "Revert to default", B_PROMPT_DEFAULT, o, 736, 378, 140);
        ui.anchor = Anchor(0.0, 1.0, 0.0, 1.0);
        boxed(ui, instance, e, MEMO, ID_PROMPT, o, None, (28, 402, 848, 78));
        let rules = prompt::effective_rules(s.ai_prompt.as_deref());
        set_text(ui.ctl[&ID_PROMPT], &prompt::to_edit_newlines(&rules));
        ui.anchor = FIXED;
    });
    set_page(PAGE_MAIN);
    update_buttons();
}

fn set_page(page: u8) {
    with(|ui| unsafe {
        ui.page = page;
        for (h, p) in &ui.pages {
            let show = *p == PAGE_ALL || *p == page;
            let _ = ShowWindow(*h, if show { SW_SHOW } else { SW_HIDE });
        }
        for id in [B_TAB_MAIN, B_TAB_OPT] {
            if let Some(h) = ui.ctl.get(&id) {
                let _ = InvalidateRect(*h, None, true);
            }
        }
        let _ = InvalidateRect(ui.hwnd, None, true);
    });
}

fn selected(ui: &Ui, id: i32) -> Option<usize> {
    let i = unsafe { SendMessageW(ui.ctl[&id], LB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
    (i >= 0).then_some(i as usize)
}

fn current(ui: &Ui) -> (Option<u32>, Option<String>) {
    let show = selected(ui, ID_SHOWS).and_then(|i| ui.show_ids.get(i).copied());
    let ep = selected(ui, ID_EPS).and_then(|i| ui.ep_guids.get(i).cloned());
    (show, ep)
}

/// List tag for an episode: OLD for one marked as already seen. A sent
/// episode keeps SENT whether or not it is seen; only the dimming differs.
fn episode_tag(e: &store::Episode) -> &'static str {
    match seen::mark(e) {
        seen::Mark::Old => "OLD  ",
        _ => state_tag(e.state),
    }
}

/// Item data 1 draws a list row dimmed (see `draw_list_item`).
fn set_dimmed(h: HWND, dim: &[bool]) {
    for (i, d) in dim.iter().enumerate() {
        unsafe {
            SendMessageW(h, LB_SETITEMDATA, WPARAM(i), LPARAM(*d as isize));
        }
    }
}

/// The selected episodes: every selected row in a multi-select list,
/// otherwise the one current row.
fn selected_guids(ui: &Ui) -> Vec<String> {
    let h = ui.ctl[&ID_EPS];
    unsafe {
        let style = GetWindowLongW(h, GWL_STYLE) as u32;
        if style & (LBS_EXTENDEDSEL as u32 | LBS_MULTIPLESEL as u32) != 0 {
            let n = SendMessageW(h, LB_GETSELCOUNT, WPARAM(0), LPARAM(0)).0.max(0) as usize;
            if n == 0 {
                return Vec::new();
            }
            let mut idx = vec![0i32; n];
            let got = SendMessageW(h, LB_GETSELITEMS, WPARAM(n), LPARAM(idx.as_mut_ptr() as isize)).0.max(0) as usize;
            return idx[..got.min(n)]
                .iter()
                .filter_map(|i| ui.ep_guids.get(*i as usize).cloned())
                .collect();
        }
    }
    current(ui).1.into_iter().collect()
}

fn state_tag(s: State) -> &'static str {
    match s {
        State::New => "NEW  ",
        State::Downloaded => "DL   ",
        State::Transcribed => "ASK AI",
        State::Ready => "READY",
        State::Delivered => "SENT ",
    }
}

/// Fill a list; an empty list is hidden so its clip parent shows
/// `empty` instead, like "No players are currently connected to the server."
fn list_is_multi(h: HWND) -> bool {
    unsafe { GetWindowLongW(h, GWL_STYLE) as u32 & LBS_EXTENDEDSEL as u32 != 0 }
}

fn selected_indices(h: HWND) -> Vec<usize> {
    unsafe {
        if list_is_multi(h) {
            let n = SendMessageW(h, LB_GETSELCOUNT, WPARAM(0), LPARAM(0)).0;
            if n <= 0 {
                return Vec::new();
            }
            let mut idx = vec![0i32; n as usize];
            let got = SendMessageW(
                h,
                LB_GETSELITEMS,
                WPARAM(n as usize),
                LPARAM(idx.as_mut_ptr() as isize),
            )
            .0;
            if got <= 0 {
                return Vec::new();
            }
            idx.into_iter()
                .take(got as usize)
                .filter_map(|i| (i >= 0).then_some(i as usize))
                .collect()
        } else {
            selected_hwnd(h).into_iter().collect()
        }
    }
}

fn selected_hwnd(h: HWND) -> Option<usize> {
    let i = unsafe { SendMessageW(h, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
    (i >= 0).then_some(i as usize)
}

fn fill_list(h: HWND, items: &[String], keep: &[usize], empty: &str) {
    unsafe {
        if let Ok(clip) = GetParent(h) {
            let w = wide(if items.is_empty() { empty } else { "" });
            let _ = SetWindowTextW(clip, PCWSTR(w.as_ptr()));
            let _ = ShowWindow(h, if items.is_empty() { SW_HIDE } else { SW_SHOWNA });
            let _ = InvalidateRect(clip, None, true);
        }
        SendMessageW(h, WM_SETREDRAW, WPARAM(0), LPARAM(0));
        SendMessageW(h, LB_RESETCONTENT, WPARAM(0), LPARAM(0));
        for it in items {
            let w = wide(it);
            SendMessageW(h, LB_ADDSTRING, WPARAM(0), LPARAM(w.as_ptr() as isize));
        }
        let keep: Vec<usize> = keep.iter().copied().filter(|k| *k < items.len()).collect();
        if list_is_multi(h) {
            for k in &keep {
                SendMessageW(h, LB_SETSEL, WPARAM(1), LPARAM(*k as isize));
            }
            if let Some(&c) = keep.last() {
                SendMessageW(h, LB_SETCARETINDEX, WPARAM(c), LPARAM(0));
            }
        } else if let Some(&k) = keep.first() {
            SendMessageW(h, LB_SETCURSEL, WPARAM(k), LPARAM(0));
        }
        SendMessageW(h, WM_SETREDRAW, WPARAM(1), LPARAM(0));
        let _ = InvalidateRect(h, None, true);
    }
}

/// The queue's list tag for an episode, if it is in the queue.
fn queue_tag(show: u32, e: &store::Episode, queue: &Queue) -> Option<&'static str> {
    queue
        .get(&JobId {
            show,
            guid: e.guid.clone(),
        })
        .and_then(|j| j.status.list_tag())
}

fn episode_label(show: u32, e: &store::Episode, queue: &Queue) -> String {
    let tag = queue_tag(show, e, queue).unwrap_or(episode_tag(e));
    format!("[{tag}] {}", e.title)
}

fn apply_queue_preview() {
    with(|ui| unsafe {
        ui.busy = true;
        let (active, extras) = {
            let sh = ui.shared.lock().unwrap();
            let active = sh.queue.active().map(|j| j.id.guid.clone());
            let extras: Vec<String> = sh
                .queue
                .jobs()
                .iter()
                .filter(|j| j.status == queue::JobStatus::Queued)
                .take(2)
                .map(|j| j.id.guid.clone())
                .collect();
            let line = sh
                .queue
                .status_line("Transcribing", 35)
                .unwrap_or_else(|| "Queue preview".into());
            status(ui, &line);
            (active, extras)
        };
        let h = ui.ctl[&ID_EPS];
        SendMessageW(h, LB_SETSEL, WPARAM(0), LPARAM(-1));
        for g in active.into_iter().chain(extras) {
            if let Some(i) = ui.ep_guids.iter().position(|x| *x == g) {
                SendMessageW(h, LB_SETSEL, WPARAM(1), LPARAM(i as isize));
                SendMessageW(h, LB_SETCARETINDEX, WPARAM(i), LPARAM(0));
            }
        }
        if let Some(&h) = ui.ctl.get(&ID_PROGRESS) {
            let _ = InvalidateRect(h, None, false);
        }
    });
    PROGRESS.store(350, std::sync::atomic::Ordering::Relaxed);
    *STAGE.lock().unwrap() = "Transcribing".into();
    show_details();
    update_buttons();
}

fn feed_link(ui: &Ui, sh: &Shared, id: u32) -> String {
    let host = if sh.settings.public_host.trim().is_empty() {
        let port = ui
            .server_addr
            .rsplit(':')
            .next()
            .unwrap_or("8737")
            .to_string();
        match ui.lan {
            Some(ip) => format!("{ip}:{port}"),
            None => {
                return "This PC's network address was not found. Enter it as \"PC address for phone\" in Options.".into()
            }
        }
    } else if sh.settings.public_host.contains(':') {
        sh.settings.public_host.trim().to_string()
    } else {
        format!("{}:{}", sh.settings.public_host.trim(), sh.settings.port)
    };
    let tok = match sh.lib.show(id) {
        Some(s) if sh.settings.require_token => format!("?token={}", s.token),
        _ => String::new(),
    };
    format!("http://{host}/feed/{id}.xml{tok}")
}

fn refresh_lists() {
    refresh_lists_keep(None);
}

/// Rebuild the lists, optionally selecting `keep_guid` (after the show list
/// already points at that episode's show).
fn refresh_lists_keep(keep_guid: Option<&str>) {
    with(|ui| {
        let keep_show = selected(ui, ID_SHOWS);
        let keep_ep = selected_indices(ui.ctl[&ID_EPS]);
        let sh = ui.shared.lock().unwrap();
        ui.show_ids = sh.lib.shows.iter().map(|s| s.id).collect();
        let names: Vec<String> = sh
            .lib
            .shows
            .iter()
            .map(|s| {
                let ready = s
                    .episodes
                    .iter()
                    .filter(|e| e.state == State::Ready)
                    .count();
                format!(
                    "{}  ({} ready)",
                    if s.title.is_empty() {
                        &s.feed_url
                    } else {
                        &s.title
                    },
                    ready
                )
            })
            .collect();
        let keep_show = keep_show.or(if names.is_empty() { None } else { Some(0) });
        let keep_show_v: Vec<usize> = keep_show.into_iter().collect();
        fill_list(
            ui.ctl[&ID_SHOWS],
            &names,
            &keep_show_v,
            "No shows yet. Paste a show's RSS link below and press Add show.",
        );
        let show_id = keep_show_v
            .first()
            .and_then(|i| ui.show_ids.get(*i).copied());
        let show = show_id.and_then(|id| sh.lib.show(id));
        let (eps, guids): (Vec<String>, Vec<String>) = show
            .map(|s| {
                s.episodes
                    .iter()
                    .map(|e| (episode_label(s.id, e, &sh.queue), e.guid.clone()))
                    .unzip()
            })
            .unwrap_or_default();
        // Dimmed while OLD or seen SENT; a queue tag shows at full brightness.
        let dim: Vec<bool> = show
            .map(|s| {
                s.episodes
                    .iter()
                    .map(|e| seen::dimmed(e) && queue_tag(s.id, e, &sh.queue).is_none())
                    .collect()
            })
            .unwrap_or_default();
        let none = if show.is_some() {
            "This show has no episodes yet."
        } else {
            "No show is selected."
        };
        let keep_ep = if let Some(g) = keep_guid {
            guids.iter().position(|x| x == g).into_iter().collect()
        } else {
            keep_ep
        };
        ui.ep_guids = guids;
        fill_list(ui.ctl[&ID_EPS], &eps, &keep_ep, none);
        set_dimmed(ui.ctl[&ID_EPS], &dim);
        if let Some(h) = ui.ctl.get(&B_QNEW) {
            let n = sh.queue.new_waiting(&sh.lib);
            let t = if n == 0 { String::new() } else { format!("Queue {n} NEW") };
            set_text(*h, &t);
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(*h, n > 0 && !ui.queue_preview);
                let _ = InvalidateRect(*h, None, true);
            }
        }
        let link = show.map(|s| feed_link(ui, &sh, s.id)).unwrap_or_default();
        set_text(ui.ctl[&ID_FEED], &link);
        if !ui.busy {
            if let Some(last) = sh.log.last() {
                set_text(ui.ctl[&ID_STATUS], last);
            }
        }
    });
    show_details();
    update_buttons();
}

fn show_details() {
    with(|ui| {
        let (show, guid) = current(ui);
        let sh = ui.shared.lock().unwrap();
        let ep = show
            .and_then(|s| sh.lib.show(s))
            .and_then(|s| s.episodes.iter().find(|e| Some(&e.guid) == guid.as_ref()));
        let text = match ep {
            None if !ui.missing.is_empty() => ui.missing.clone(),
            None => {
                "Add a show with its RSS link, pick an episode, then press Download + transcribe."
                    .to_string()
            }
            Some(e) => {
                let mut t = format!("{}\n{}\n\n", e.title, e.pub_date);
                if !e.record.sha256.is_empty() {
                    t.push_str(&format!(
                        "Length {}\nSHA-256 {}\n",
                        format_time(e.record.duration),
                        e.record.sha256
                    ));
                }
                if !e.record.codec.is_empty() {
                    t.push_str(&format!("{}\n", source_line(e, &sh.settings)));
                }
                match e.state {
                    State::New if e.seen => t.push_str("\nNot downloaded yet. Marked as already seen (OLD); right-click to mark it unseen."),
                    State::New => t.push_str("\nNot downloaded yet."),
                    State::Downloaded => t.push_str("\nDownloaded. Press Download + transcribe to transcribe."),
                    State::Transcribed => t.push_str("\nTranscribed. Copy the AI prompt, paste it into your AI, then paste its reply below and press Check cuts."),
                    State::Ready | State::Delivered => {
                        t.push_str(&format!(
                            "\nCuts ({} removed):\n",
                            format_time(removed_seconds(&e.record.cuts))
                        ));
                        for c in &e.record.cuts {
                            t.push_str(&format!("  {} - {}\n", format_time(c.start), format_time(c.end)));
                            append_cut_words(&mut t, &e.record.transcript, c.start, c.end);
                        }
                        t.push_str(if e.state == State::Ready {
                            "\nIn the feed. It is deleted after one full download."
                        } else if e.seen {
                            "\nSent: downloaded once by your podcast app and deleted. It counts as seen; right-click to mark it unseen. Regenerate to put it back in the feed."
                        } else {
                            "\nSent: downloaded once by your podcast app and deleted. Regenerate to put it back in the feed."
                        });
                    }
                }
                t
            }
        };
        drop(sh);
        if ui.pending.is_none() && !bulk_pending() {
            set_text(ui.ctl[&ID_VIEW], &text);
        }
    });
}

/// Words from the transcript that overlap a cut, indented under its times.
fn append_cut_words(t: &mut String, transcript: &str, start: f64, end: f64) {
    let words = transcript::text_in_range(transcript, start, end);
    t.push_str("  ");
    if words.is_empty() {
        t.push_str("(no transcript text in this range)");
    } else {
        t.push_str(&words);
    }
    t.push('\n');
}

/// e.g. "Source mp3 55 kbps stereo (identical channels) -> Opus 64 kbps mono (Auto)".
fn source_line(e: &store::Episode, s: &Settings) -> String {
    let r = &e.record;
    let mut src = r.codec.clone();
    if let Some(k) = r.source_kbps {
        src.push_str(&format!(" {k} kbps"));
    }
    src.push_str(&match (r.channels, r.identical) {
        (0, _) => String::new(),
        (1, _) => " mono".into(),
        (2, Some(true)) => " stereo (identical channels)".into(),
        (2, Some(false)) => " stereo".into(),
        (2, None) => " stereo (not checked)".into(),
        (n, _) => format!(" {n} channels"),
    });
    let done = r.opus_kbps > 0 && matches!(e.state, State::Ready | State::Delivered);
    let (kbps, mono, how) = if done {
        (r.opus_kbps, r.out_mono, String::new())
    } else {
        let t = pipeline::target(s, e);
        let how = match (t.auto_kbps, t.auto_channels) {
            (true, true) => " (Auto)",
            (true, false) => " (Auto bitrate)",
            (false, true) => " (Auto channels)",
            (false, false) => " (set in Options)",
        };
        (t.kbps, t.mono, how.to_string())
    };
    format!(
        "Source {src} \u{2192} Opus {kbps} kbps {}{how}",
        if mono { "mono" } else { "stereo" }
    )
}

fn update_buttons() {
    with(|ui| unsafe {
        let (show, guid) = current(ui);
        let sh = ui.shared.lock().unwrap();
        let st = show
            .and_then(|s| sh.lib.show(s))
            .and_then(|s| s.episodes.iter().find(|e| Some(&e.guid) == guid.as_ref()))
            .map(|e| e.state);
        let selected_eligible = {
            selected_indices(ui.ctl[&ID_EPS]).iter().any(|&i| {
                ui.ep_guids
                    .get(i)
                    .and_then(|g| {
                        show.and_then(|s| sh.lib.show(s))
                            .and_then(|s| s.episodes.iter().find(|e| e.guid == *g))
                    })
                    .is_some_and(|e| Queue::can_enqueue(e.state))
            })
        };
        let pending = sh.queue.pending_count();
        let any_transcribed = sh
            .lib
            .shows
            .iter()
            .flat_map(|s| &s.episodes)
            .any(|e| e.state == State::Transcribed && e.record.short_hash().is_some());
        drop(sh);
        let idle = !ui.busy;
        let en = |id: i32, on: bool| {
            if let Some(h) = ui.ctl.get(&id) {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(*h, on);
            }
        };
        en(B_ADD, idle);
        en(B_REFRESH, idle && !ui.show_ids.is_empty());
        en(B_REFRESH_MORE, idle && !ui.show_ids.is_empty());
        if let Some(h) = ui.ctl.get(&B_AUTOQ) {
            SetWindowLongPtrW(*h, GWLP_USERDATA, ui.autoq_on as isize);
            let _ = InvalidateRect(*h, None, false);
        }
        if let Some(h) = ui.ctl.get(&B_BEEP) {
            SetWindowLongPtrW(*h, GWLP_USERDATA, ui.beep_on as isize);
            let _ = InvalidateRect(*h, None, false);
        }
        if let Some(h) = ui.ctl.get(&B_SILENCE) {
            SetWindowLongPtrW(*h, GWLP_USERDATA, ui.trim_on as isize);
            let _ = InvalidateRect(*h, None, false);
        }
        en(B_PROCESS, selected_eligible || (idle && pending > 0));
        en(B_PROMPT, st == Some(State::Transcribed));
        en(B_BULK, any_transcribed);
        en(B_CHECK, any_transcribed);
        en(
            B_APPROVE,
            idle && (bulk_pending() || ui.pending.is_some() && st == Some(State::Transcribed)),
        );
        en(B_REGEN, idle && st == Some(State::Delivered));
        en(B_EXPORT, idle && st == Some(State::Ready));
        en(B_COPYFEED, show.is_some());
        en(B_CANCEL, ui.busy);
        SetWindowLongPtrW(ui.ctl[&B_TOKEN], GWLP_USERDATA, ui.token_on as isize);
        let ch = wide(match ui.channels {
            store::Channels::Auto => {
                "Auto (mono when the source is mono or both channels are the same)"
            }
            c => c.label(),
        });
        let _ = SetWindowTextW(ui.ctl[&B_CHANNELS], PCWSTR(ch.as_ptr()));
        let _ = InvalidateRect(ui.ctl[&B_TOKEN], None, false);
        let _ = InvalidateRect(ui.ctl[&B_CHANNELS], None, false);
        let model = if ui.models.is_empty() {
            "No ggml-*.bin model next to Podcast Trim.exe".to_string()
        } else {
            let cur = ui
                .models
                .iter()
                .find(|m| m.eq_ignore_ascii_case(&ui.model))
                .unwrap_or(&ui.models[0]);
            cur.clone()
        };
        let mw = wide(&model);
        let _ = SetWindowTextW(ui.ctl[&B_MODEL], PCWSTR(mw.as_ptr()));
    });
}

thread_local! {
    /// The episode the right-click menu was opened on.
    static MENU_EP: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Cuts from a checked reply covering several episodes, waiting for approval.
    static BULK: RefCell<Vec<pipeline::BulkCut>> = const { RefCell::new(Vec::new()) };
}

/// Progress for one episode of a bulk cut: "Cutting 2 of 3: Title".
struct Labeled<'a>(&'a str);

impl Env for Labeled<'_> {
    fn fetch(&self, url: &str, dest: &Path) -> Result<(), String> {
        SysEnv.fetch(url, dest)
    }
    fn run(&self, program: &str, args: &[String]) -> Result<String, String> {
        SysEnv.run(program, args)
    }
    fn run_watch(&self, program: &str, args: &[String], line: &mut dyn FnMut(&str)) -> Result<String, String> {
        SysEnv.run_watch(program, args, line)
    }
    fn progress(&self, _stage: &str, fraction: f64) {
        set_progress(self.0, fraction);
    }
}

/// Select this episode in the lists so Details and Approve and cut follow it.
fn select_episode(show: u32, guid: &str) {
    with(|ui| unsafe {
        if let Some(i) = ui.show_ids.iter().position(|&id| id == show) {
            SendMessageW(ui.ctl[&ID_SHOWS], LB_SETCURSEL, WPARAM(i), LPARAM(0));
        }
    });
    refresh_lists_keep(Some(guid));
}

/// Details text for a checked bulk reply.
fn bulk_summary(list: &[pipeline::BulkCut]) -> String {
    let mut t = format!("Cut lists for {}:\n", store::plural(list.len(), "episode"));
    for b in list {
        t.push_str(&format!(
            "\n{}\n  {} cut(s), {} removed\n",
            b.title,
            b.cuts.len(),
            format_time(removed_seconds(&b.cuts))
        ));
        for c in &b.cuts {
            t.push_str(&format!("  {} - {}\n", format_time(c.start), format_time(c.end)));
        }
    }
    t.push_str("\nPress Approve and cut to cut them all, one after another.");
    t
}

fn bulk_pending() -> bool {
    BULK.with(|b| !b.borrow().is_empty())
}

/// Right-click on the episode list: select the row under the pointer (unless
/// it is already part of the selection) and open the seen/unseen menu.
unsafe fn episode_menu(lp: LPARAM) {
    // Marks can change while a job or the queue runs.
    let Some(list) = with(|ui| ui.ctl[&ID_EPS]) else {
        return;
    };
    if !IsWindowVisible(list).as_bool() {
        return;
    }
    let mut pt = windows::Win32::Foundation::POINT {
        x: (lp.0 & 0xffff) as i16 as i32,
        y: ((lp.0 >> 16) & 0xffff) as i16 as i32,
    };
    let keyboard = pt.x == -1 && pt.y == -1;
    // wParam names the clicked window, but which one varies (the list or
    // its clip parent), so test the point against the list instead.
    let mut lr = RECT::default();
    let _ = GetWindowRect(list, &mut lr);
    let on_list = pt.x >= lr.left && pt.x < lr.right && pt.y >= lr.top && pt.y < lr.bottom;
    if keyboard && windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() != list || !keyboard && !on_list {
        return;
    }
    let row = if keyboard {
        let cur = SendMessageW(list, LB_GETCARETINDEX, WPARAM(0), LPARAM(0)).0;
        let mut r = RECT::default();
        if cur < 0 || SendMessageW(list, LB_GETITEMRECT, WPARAM(cur as usize), LPARAM(&mut r as *mut _ as isize)).0 < 0 {
            return;
        }
        pt = windows::Win32::Foundation::POINT { x: r.left + 20, y: r.bottom };
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(list, &mut pt);
        cur as usize
    } else {
        let mut c = pt;
        let _ = windows::Win32::Graphics::Gdi::ScreenToClient(list, &mut c);
        let hit = SendMessageW(list, LB_ITEMFROMPOINT, WPARAM(0), LPARAM(((c.y as isize & 0xffff) << 16) | (c.x as isize & 0xffff))).0;
        if (hit >> 16) & 0xffff != 0 {
            return; // below the last row
        }
        (hit & 0xffff) as usize
    };
    let selected = SendMessageW(list, LB_GETSEL, WPARAM(row), LPARAM(0)).0 > 0;
    if !selected {
        let multi = GetWindowLongW(list, GWL_STYLE) as u32
            & (LBS_EXTENDEDSEL as u32 | LBS_MULTIPLESEL as u32)
            != 0;
        if multi {
            SendMessageW(list, LB_SETSEL, WPARAM(0), LPARAM(-1));
            SendMessageW(list, LB_SETSEL, WPARAM(1), LPARAM(row as isize));
        } else {
            SendMessageW(list, LB_SETCURSEL, WPARAM(row), LPARAM(0));
        }
        on_command(ID_EPS, LBN_SELCHANGE);
    }
    let guid = with(|ui| ui.ep_guids.get(row).cloned()).flatten();
    if guid.is_none() {
        return;
    }
    MENU_EP.with(|m| *m.borrow_mut() = guid);
    open_menu(pt.x, pt.y, ID_EPS, SEEN_MENU.iter().map(|s| s.to_string()).collect());
}

/// A pick from `SEEN_MENU`.
fn seen_menu_pick(item: usize) {
    let Some(clicked) = MENU_EP.with(|m| m.borrow_mut().take()) else {
        return;
    };
    with(|ui| {
        let Some(show) = current(ui).0 else {
            return;
        };
        let picked = selected_guids(ui);
        let mut sh = ui.shared.lock().unwrap();
        let Some(s) = sh.lib.show_mut(show) else {
            return;
        };
        let (n, what) = match item {
            0 => (seen::set(s, &picked, true), "seen"),
            1 => (seen::set(s, &picked, false), "unseen"),
            2 => (seen::set_older(s, &clicked, true), "seen"),
            3 => (seen::set_older(s, &clicked, false), "unseen"),
            _ => return,
        };
        let msg = if n == 0 {
            format!("Nothing to change: those episodes are already marked {what}.")
        } else {
            format!("Marked {} as {what}.", store::plural(n, "episode"))
        };
        sh.note(msg);
        sh.save();
    });
    refresh_lists();
}

/// Run `job` on a worker thread with the shared state, then refresh.
fn background(
    label: &str,
    job: impl FnOnce(&SharedRef) -> Result<String, String> + Send + 'static,
) {
    CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
    PROGRESS.store(0, std::sync::atomic::Ordering::Relaxed);
    *STAGE.lock().unwrap() = label.to_string();
    let Some((shared, hraw)) = with(|ui| {
        ui.busy = true;
        status(ui, &format!("{label}..."));
        (ui.shared.clone(), ui.hwnd.0 as isize)
    }) else {
        return;
    };
    update_buttons();
    std::thread::spawn(move || {
        let msg = match job(&shared) {
            Ok(m) => m,
            Err(e) if e == CANCELLED => {
                "Cancelled. Steps that had already finished are kept.".to_string()
            }
            Err(e) => format!("Error: {e}"),
        };
        PROGRESS.store(0, std::sync::atomic::Ordering::Relaxed);
        STAGE.lock().unwrap().clear();
        {
            let mut sh = shared.lock().unwrap();
            sh.note(msg);
            sh.save();
        }
        unsafe {
            let _ = PostMessageW(HWND(hraw as _), WM_REFRESH, WPARAM(1), LPARAM(0));
        }
    });
}

/// Take a copy of an episode, work on it without the lock, write it back.
fn episode_job(
    show: u32,
    guid: String,
    work: impl FnOnce(&Settings, &Paths, &mut store::Episode) -> Result<String, String> + Send + 'static,
) -> impl FnOnce(&SharedRef) -> Result<String, String> + Send + 'static {
    move |shared| {
        let (settings, conf, root, mut ep) = {
            let sh = shared.lock().unwrap();
            let ep = sh
                .lib
                .show(show)
                .and_then(|s| s.episodes.iter().find(|e| e.guid == guid))
                .cloned()
                .ok_or("episode is gone")?;
            (
                sh.settings.clone(),
                sh.conf.clone(),
                sh.paths.root.clone(),
                ep,
            )
        };
        let settings = tools::resolve(&settings, &conf, &tools::exe_dir())?;
        let paths = Paths::new(root);
        let res = work(&settings, &paths, &mut ep);
        if res.is_ok() && ep.state == State::Ready && !ep.image_url.is_empty() {
            artwork::ensure_episode_url(&paths, show, &ep.image_url, &net::get);
        }
        let mut sh = shared.lock().unwrap();
        if let Some(slot) = sh
            .lib
            .show_mut(show)
            .and_then(|s| s.episodes.iter_mut().find(|e| e.guid == guid))
        {
            *slot = ep;
        }
        res
    }
}

fn post_refresh(hraw: isize, done: bool) {
    unsafe {
        let _ = PostMessageW(
            HWND(hraw as _),
            WM_REFRESH,
            WPARAM(if done { 1 } else { 0 }),
            LPARAM(0),
        );
    }
}

fn write_episode(shared: &SharedRef, show: u32, guid: &str, ep: store::Episode) {
    let mut sh = shared.lock().unwrap();
    if let Some(slot) = sh
        .lib
        .show_mut(show)
        .and_then(|s| s.episodes.iter_mut().find(|e| e.guid == guid))
    {
        *slot = ep;
    }
    sh.save();
}

fn set_job_status(shared: &SharedRef, id: &JobId, status: queue::JobStatus) {
    let mut sh = shared.lock().unwrap();
    sh.queue.set_status(id, status);
    let _ = sh.queue.save(&sh.paths.queue());
}

fn process_queue_job(shared: &SharedRef, show: u32, guid: String) -> Result<String, String> {
    let (settings, conf, root, mut ep) = {
        let sh = shared.lock().unwrap();
        let ep = sh
            .lib
            .show(show)
            .and_then(|s| s.episodes.iter().find(|e| e.guid == guid))
            .cloned()
            .ok_or("That episode is gone.")?;
        (
            sh.settings.clone(),
            sh.conf.clone(),
            sh.paths.root.clone(),
            ep,
        )
    };
    if !Queue::can_enqueue(ep.state) && ep.state != State::Transcribed {
        return Err("This episode has already been transcribed.".into());
    }
    if ep.state == State::Transcribed {
        return Ok(format!("{} is already transcribed.", ep.title));
    }
    let settings = tools::resolve(&settings, &conf, &tools::exe_dir())?;
    let paths = Paths::new(root);
    let id = JobId {
        show,
        guid: guid.clone(),
    };
    let title = ep.title.clone();
    let result = (|| {
        if ep.state == State::New {
            set_job_status(shared, &id, queue::JobStatus::Downloading);
            pipeline::download(&SysEnv, &settings, &paths, show, &mut ep)?;
            if cancelled() {
                return Err(CANCELLED.into());
            }
        }
        set_job_status(shared, &id, queue::JobStatus::Transcribing);
        pipeline::transcribe(&SysEnv, &settings, &paths, show, &mut ep)?;
        Ok(format!("Transcribed {}. Press Copy AI prompt.", title))
    })();
    write_episode(shared, show, &guid, ep);
    result
}

/// Start the worker if the queue has pending jobs and nothing is already running.
fn start_queue() {
    if with(|ui| ui.busy || ui.queue_preview).unwrap_or(true) {
        return;
    }
    if with(|ui| ui.shared.lock().unwrap().queue.is_idle()).unwrap_or(true) {
        return;
    }
    background("Working through the queue", move |shared| {
        let hraw = MAIN.load(std::sync::atomic::Ordering::Relaxed);
        let mut last = String::new();
        loop {
            if cancelled() {
                let mut sh = shared.lock().unwrap();
                sh.queue.cancel_all_pending();
                sh.save();
                break;
            }
            let job = {
                let mut sh = shared.lock().unwrap();
                let j = sh.queue.begin_next().cloned();
                let _ = sh.queue.save(&sh.paths.queue());
                j
            };
            let Some(job) = job else {
                break;
            };
            post_refresh(hraw, false);
            match process_queue_job(shared, job.id.show, job.id.guid.clone()) {
                Ok(m) => {
                    set_job_status(shared, &job.id, queue::JobStatus::Done);
                    last = m;
                }
                Err(e) if e == CANCELLED => {
                    let mut sh = shared.lock().unwrap();
                    sh.queue.cancel_all_pending();
                    sh.save();
                    break;
                }
                Err(e) => {
                    set_job_status(shared, &job.id, queue::JobStatus::Failed(e.clone()));
                    last = format!(
                        "Error on {}: {e}. Continuing with the next episode.",
                        job.title
                    );
                }
            }
            post_refresh(hraw, false);
        }
        if cancelled() {
            return Err(CANCELLED.into());
        }
        let (done, failed, leftover) = {
            let sh = shared.lock().unwrap();
            (
                sh.queue.done_count(),
                sh.queue.failed_count(),
                sh.queue.queued_count(),
            )
        };
        if done + failed <= 1 && leftover == 0 && !last.is_empty() {
            Ok(last)
        } else {
            Ok(format!(
                "Queue finished: {} transcribed, {} failed.",
                done, failed
            ))
        }
    });
}

/// Check every show for new episodes. With `then_queue`, or with
/// `[episodes] queue-after-refresh` on, every NEW episode is queued after.
fn check_for_new(then_queue: bool) {
    if with(|ui| ui.busy).unwrap_or(true) {
        return;
    }
    let then_queue = then_queue || with(|ui| ui.shared.lock().unwrap().conf.queue_after_refresh()).unwrap_or(false);
            const STAGE: &str = "Checking every show for new episodes";
            background(STAGE, move |shared| {
                let targets: Vec<refresh::Target> = shared
                    .lock()
                    .unwrap()
                    .lib
                    .shows
                    .iter()
                    .map(|s| {
                        let name = if s.title.trim().is_empty() {
                            &s.feed_url
                        } else {
                            &s.title
                        };
                        (s.id, name.clone(), s.feed_url.clone())
                    })
                    .collect();
                let apply = |id: u32, feed: &rss::SourceFeed| {
                    let mut sh = shared.lock().unwrap();
                    sh.lib.show_mut(id).map(|s| pipeline::merge_feed(s, feed))
                };
                let done = |n: usize, total: usize| set_progress(STAGE, n as f64 / total as f64);
                let out = refresh::check_all(&targets, 4, &net::get, &apply, &cancelled, &done);
                if !cancelled() {
                    let (paths, items): (Paths, Vec<_>) = {
                        let sh = shared.lock().unwrap();
                        let items = targets
                            .iter()
                            .filter_map(|(id, _, _)| sh.lib.show(*id))
                            .map(|s| artwork::collect_show_urls(s, 10))
                            .collect();
                        (Paths::new(sh.paths.root.clone()), items)
                    };
                    artwork::sync_shows(&paths, &items, 4, &net::get, &cancelled);
                }
                let mut msg = refresh::summary(&out, targets.len(), out.len() < targets.len());
                if then_queue && !cancelled() {
                    let mut sh = shared.lock().unwrap();
                    let lib = sh.lib.clone();
                    let (waiting, max_show) = sh.queue.new_waiting_counts(&lib, None);
                    if waiting == 0 {
                        msg.push_str(" No NEW episodes to queue.");
                    } else if Queue::add_new_needs_confirm(waiting, max_show) {
                        *AUTOQUEUE_ASK.lock().unwrap() = Some(None);
                        msg.push_str(&format!(
                            " {} waiting. Confirm in the next dialog to queue them.",
                            store::plural(waiting, "NEW episode")
                        ));
                    } else {
                        let (added, _) = sh.queue.add_new(&lib, None);
                        let _ = sh.queue.save(&sh.paths.queue());
                        msg.push_str(&format!(
                            " Queued {}.",
                            store::plural(added, "NEW episode")
                        ));
                    }
                }
                Ok(msg)
            });
        }

fn autoqueue_confirm_text(total: usize, max_per_show: usize, only_show: Option<u32>) -> String {
    if only_show.is_some() {
        format!(
            "This would queue {} in this show. That includes every NEW episode already in the show, not only ones found just now. Queue them anyway?",
            store::plural(total, "NEW episode")
        )
    } else {
        format!(
            "This would queue {} ({} in one show). That includes every NEW episode already in the library, not only ones found just now. Queue them anyway?",
            store::plural(total, "NEW episode"),
            max_per_show
        )
    }
}

fn ask_yes_no(hwnd: HWND, title: &str, text: &str) -> bool {
    unsafe {
        let title = wide(title);
        let text = wide(text);
        MessageBoxW(
            hwnd,
            windows::core::PCWSTR(text.as_ptr()),
            windows::core::PCWSTR(title.as_ptr()),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

/// Queue every NEW episode (of one show, or of all) and start the queue.
fn queue_all_new(only: Option<u32>) {
    if with(|ui| ui.queue_preview).unwrap_or(true) {
        return;
    }
    let (waiting, max_show, hwnd) = with(|ui| {
        let sh = ui.shared.lock().unwrap();
        let (n, m) = sh.queue.new_waiting_counts(&sh.lib, only);
        (n, m, ui.hwnd)
    })
    .unwrap_or((0, 0, HWND::default()));
    if waiting > 0 && Queue::add_new_needs_confirm(waiting, max_show) {
        let text = autoqueue_confirm_text(waiting, max_show, only);
        if !ask_yes_no(hwnd, "Queue NEW episodes", &text) {
            with(|ui| status(ui, "Queue NEW cancelled."));
            return;
        }
    }
    let msg = with(|ui| {
        let mut sh = ui.shared.lock().unwrap();
        let lib = sh.lib.clone();
        let (added, _) = sh.queue.add_new(&lib, only);
        let m = match (added, only) {
            (0, Some(_)) => "No NEW episodes in this show to queue. OLD, SENT, transcribed and already queued episodes are left out.".to_string(),
            (0, None) => "No NEW episodes to queue. OLD, SENT, transcribed and already queued episodes are left out.".to_string(),
            _ => format!("Queued {}.", store::plural(added, "NEW episode")),
        };
        // Kept in the log so the next list refresh shows it rather than an older line.
        sh.note(m.clone());
        sh.save();
        Some(m)
    })
    .flatten();
    if let Some(m) = msg {
        refresh_lists();
        with(|ui| status(ui, &m));
        update_buttons();
        start_queue();
    }
}

/// Right-click on the show list. Returns whether the click was on it.
unsafe fn show_menu(lp: LPARAM) -> bool {
    let Some(list) = with(|ui| ui.ctl[&ID_SHOWS]) else {
        return false;
    };
    let pt = windows::Win32::Foundation::POINT {
        x: (lp.0 & 0xffff) as i16 as i32,
        y: ((lp.0 >> 16) & 0xffff) as i16 as i32,
    };
    let mut lr = RECT::default();
    let _ = GetWindowRect(list, &mut lr);
    if !IsWindowVisible(list).as_bool() || pt.x < lr.left || pt.x >= lr.right || pt.y < lr.top || pt.y >= lr.bottom {
        return false;
    }
    let mut c = pt;
    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(list, &mut c);
    let hit = SendMessageW(list, LB_ITEMFROMPOINT, WPARAM(0), LPARAM(((c.y as isize & 0xffff) << 16) | (c.x as isize & 0xffff))).0;
    if (hit >> 16) & 0xffff == 0 {
        SendMessageW(list, LB_SETCURSEL, WPARAM((hit & 0xffff) as usize), LPARAM(0));
        refresh_lists();
        update_buttons();
    }
    open_menu_w(pt.x, pt.y, QUEUE_MENU_W, ID_SHOWS, SHOW_MENU.iter().map(|s| s.to_string()).collect());
    true
}

fn enqueue_selected_and_run() {
    let msg = with(|ui| {
        let show = selected(ui, ID_SHOWS).and_then(|i| ui.show_ids.get(i).copied());
        let Some(show) = show else {
            return "Pick a show first.".to_string();
        };
        let guids: Vec<String> = selected_indices(ui.ctl[&ID_EPS])
            .into_iter()
            .filter_map(|i| ui.ep_guids.get(i).cloned())
            .collect();
        let mut sh = ui.shared.lock().unwrap();
        let Some(s) = sh.lib.show(show) else {
            return "That show is gone.".to_string();
        };
        let show_title = if s.title.is_empty() {
            s.feed_url.clone()
        } else {
            s.title.clone()
        };
        let items: Vec<_> = if guids.is_empty() {
            Vec::new()
        } else {
            guids
                .iter()
                .filter_map(|g| {
                    s.episodes.iter().find(|e| e.guid == *g).map(|e| {
                        (
                            JobId {
                                show,
                                guid: e.guid.clone(),
                            },
                            e.title.clone(),
                            show_title.clone(),
                            e.state,
                        )
                    })
                })
                .collect()
        };
        let (added, skipped) = if items.is_empty() {
            (0, 0)
        } else {
            sh.queue.add_many(items)
        };
        sh.save();
        let pending = sh.queue.pending_count();
        if added == 0 && pending == 0 {
            if skipped > 0 {
                "Those episodes are already transcribed or already in the queue.".into()
            } else {
                "Pick one or more episodes, then press Download + transcribe.".into()
            }
        } else if added == 0 {
            format!(
                "{} already in the queue. Press Download + transcribe to continue.",
                store::plural(pending, "episode")
            )
        } else if ui.busy {
            format!(
                "Added {} to the queue ({} waiting).",
                store::plural(added, "episode"),
                pending
            )
        } else {
            format!("Queued {}.", store::plural(added, "episode"))
        }
    });
    if let Some(msg) = msg {
        with(|ui| status(ui, &msg));
    }
    refresh_lists();
    start_queue();
}

fn on_command(id: i32, code: u32) {
    if code == LBN_SELCHANGE {
        if id == ID_SHOWS {
            with(|ui| unsafe {
                SendMessageW(ui.ctl[&ID_EPS], LB_SETSEL, WPARAM(0), LPARAM(-1));
                SendMessageW(ui.ctl[&ID_EPS], LB_SETCURSEL, WPARAM(usize::MAX), LPARAM(0));
            });
            refresh_lists();
        }
        with(|ui| ui.pending = None);
        BULK.with(|b| b.borrow_mut().clear());
        show_details();
        update_buttons();
        return;
    }
    let Some((show, guid, hwnd)) = with(|ui| {
        let (s, g) = current(ui);
        (s, g, ui.hwnd)
    }) else {
        return;
    };
    match id {
        B_ADD => {
            let url = with(|ui| get_text(ui.ctl[&ID_URL]))
                .unwrap_or_default()
                .trim()
                .to_string();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                with(|ui| {
                    status(
                        ui,
                        "Paste the show's RSS link (starting with http:// or https://) first.",
                    )
                });
                return;
            }
            background("Reading feed", move |shared| {
                let xml = net::get(&url)?;
                let feed = rss::parse(&String::from_utf8_lossy(&xml))?;
                let (n, old, item, paths) = {
                    let mut sh = shared.lock().unwrap();
                    if sh.lib.shows.iter().any(|s| s.feed_url == url) {
                        return Err("That show is already in the list.".into());
                    }
                    let keep_new = sh.conf.new_on_add();
                    let id = sh.lib.add_show(feed.title.clone(), url);
                    let show = sh.lib.show_mut(id).unwrap();
                    let n = pipeline::merge_feed(show, &feed);
                    let old = seen::apply_rule(show, keep_new);
                    (
                        n,
                        old,
                        artwork::collect_show_urls(show, 10),
                        Paths::new(sh.paths.root.clone()),
                    )
                };
                artwork::sync_show_item(&paths, &item, &net::get);
                Ok(if old == 0 {
                    format!("Added {} with {}.", feed.title, store::plural(n, "episode"))
                } else {
                    format!(
                        "Added {} with {}: the newest {} NEW, {} OLD (already seen).",
                        feed.title,
                        store::plural(n, "episode"),
                        n - old,
                        old
                    )
                })
            });
            with(|ui| set_text(ui.ctl[&ID_URL], ""));
        }
        B_REFRESH => check_for_new(false),
        B_PROCESS => enqueue_selected_and_run(),
        B_PROMPT => {
            let text = with(|ui| {
                let sh = ui.shared.lock().unwrap();
                let s = show.and_then(|s| sh.lib.show(s))?;
                let e = s.episodes.iter().find(|e| Some(&e.guid) == guid.as_ref())?;
                let rules = prompt::effective_rules(sh.settings.ai_prompt.as_deref());
                Some(prompt::build(
                    &rules,
                    &s.title,
                    &e.title,
                    &format_time(e.record.duration),
                    e.record.short_hash()?,
                    &e.record.transcript,
                ))
            })
            .flatten();
            if let Some(t) = text {
                let ok = copy_to_clipboard(hwnd, &t);
                with(|ui| {
                    status(
                        ui,
                        if ok {
                            "Prompt and transcript copied. Paste them into your AI, then paste its reply in the box on the right."
                        } else {
                            "Could not open the clipboard."
                        },
                    )
                });
            }
        }
        B_CHECK => {
            BULK.with(|b| b.borrow_mut().clear());
            // Single-hash replies are matched by hash, like a bulk reply,
            // even when another transcribed episode is selected.
            let outcome = with(|ui| {
                let reply = get_text(ui.ctl[&ID_REPLY]);
                let sh = ui.shared.lock().unwrap();
                let sections = cutlist::parse_sections(&reply).map(|s| s.len()).unwrap_or(0);
                if sections > 1 {
                    let res = pipeline::check_bulk(&sh.lib, &reply);
                    let settings = sh.settings.clone();
                    let paths = Paths::new(sh.paths.root.clone());
                    let eps: Vec<Option<store::Episode>> = match &res {
                        Ok(list) => list
                            .iter()
                            .map(|b| {
                                sh.lib
                                    .show(b.show)
                                    .and_then(|s| s.episodes.iter().find(|e| e.guid == b.guid))
                                    .cloned()
                            })
                            .collect(),
                        Err(_) => Vec::new(),
                    };
                    drop(sh);
                    ui.pending = None;
                    match res {
                        Ok(mut list) => {
                            let mut notes = 0usize;
                            for (b, ep) in list.iter_mut().zip(eps) {
                                let Some(ep) = ep else { continue };
                                let (cuts, note) = refine_cuts(ui, &settings, &paths, b.show, &ep, std::mem::take(&mut b.cuts));
                                b.cuts = cuts;
                                if note.as_deref()
                                    == Some("Silence after cuts and at the start/end was also removed.")
                                {
                                    notes += 1;
                                }
                            }
                            set_text(ui.ctl[&ID_VIEW], &bulk_summary(&list));
                            let mut st = format!(
                                "Cut lists for {} checked. Review them in Details.",
                                store::plural(list.len(), "episode")
                            );
                            if notes > 0 {
                                st.push_str(" Silence after cuts and at the start/end was also removed.");
                            }
                            status(ui, &st);
                            BULK.with(|b| *b.borrow_mut() = list);
                        }
                        Err(e) => status(ui, &format!("The reply was not accepted: {e}")),
                    }
                    return None;
                }
                let res = pipeline::check_one(&sh.lib, &reply);
                match res {
                    Ok(b) => {
                        let Some(ep) = sh
                            .lib
                            .show(b.show)
                            .and_then(|s| s.episodes.iter().find(|e| e.guid == b.guid))
                            .cloned()
                        else {
                            ui.pending = None;
                            status(ui, "The reply was not accepted: that episode is gone.");
                            return None;
                        };
                        let redirected = show != Some(b.show) || guid.as_ref() != Some(&b.guid);
                        let for_line = format!("Cuts are for: {} - {}", b.show_title, b.title);
                        let paths = Paths::new(sh.paths.root.clone());
                        let settings = sh.settings.clone();
                        drop(sh);
                        let (cuts, note) = refine_cuts(ui, &settings, &paths, b.show, &ep, b.cuts);
                        let args = ffargs::cut_args(
                            &paths.original(b.show, &ep),
                            &paths.cleaned(b.show, &ep),
                            &cuts,
                            ep.record.duration,
                            pipeline::target(&settings, &ep).kbps,
                            pipeline::target(&settings, &ep).mono,
                            settings.beep_on_cut,
                        );
                        let mut t = String::new();
                        if redirected {
                            t.push_str(&for_line);
                            t.push_str("\n\n");
                        }
                        t.push_str(&format!(
                            "{} cut(s), {} removed:\n",
                            cuts.len(),
                            format_time(removed_seconds(&cuts))
                        ));
                        for c in &cuts {
                            t.push_str(&format!(
                                "  {} - {}  ({})\n",
                                format_time(c.start),
                                format_time(c.end),
                                format_time(c.end - c.start)
                            ));
                            append_cut_words(&mut t, &ep.record.transcript, c.start, c.end);
                            t.push('\n');
                        }
                        if let Some(n) = &note {
                            t.push('\n');
                            t.push_str(n);
                            t.push('\n');
                        }
                        t.push_str("\nffmpeg command the app will run:\n");
                        t.push_str(&ffargs::display("ffmpeg.exe", &args));
                        t.push_str("\n\nPress Approve and cut to go ahead.");
                        let mut st = if redirected {
                            format!("{for_line}. Review the cut list in Details.")
                        } else {
                            "Cut list checked. Review it in Details.".into()
                        };
                        if let Some(n) = note {
                            st.push(' ');
                            st.push_str(&n);
                        }
                        ui.pending = Some((b.show, b.guid.clone(), cuts));
                        set_text(ui.ctl[&ID_VIEW], &t);
                        status(ui, &st);
                        Some((b.show, b.guid, t, st, redirected))
                    }
                    Err(e) => {
                        ui.pending = None;
                        status(ui, &format!("The reply was not accepted: {e}"));
                        None
                    }
                }
            })
            .flatten();
            if let Some((s, g, text, st, redirected)) = outcome {
                if redirected {
                    select_episode(s, &g);
                    with(|ui| {
                        set_text(ui.ctl[&ID_VIEW], &text);
                        status(ui, &st);
                    });
                }
            }
            update_buttons();
        }
        B_APPROVE if bulk_pending() => {
            let list = BULK.with(|b| std::mem::take(&mut *b.borrow_mut()));
            with(|ui| set_text(ui.ctl[&ID_REPLY], ""));
            background("Cutting", move |shared| {
                let total = list.len();
                let mut done = Vec::new();
                let mut failed = Vec::new();
                for (i, b) in list.into_iter().enumerate() {
                    if cancelled() {
                        return Err(CANCELLED.into());
                    }
                    let label = format!("Cutting {} of {total}: {}", i + 1, b.title);
                    let (s, cuts) = (b.show, b.cuts);
                    let res = episode_job(b.show, b.guid, move |st, p, ep| {
                        pipeline::apply_cuts(&Labeled(&label), st, p, s, ep, cuts)?;
                        Ok(String::new())
                    })(shared);
                    match res {
                        Ok(_) => done.push(b.title),
                        Err(e) if e == CANCELLED => return Err(e),
                        Err(e) => failed.push(format!("\"{}\" failed: {e}", b.title)),
                    }
                }
                Ok(if failed.is_empty() {
                    format!("{} cut and ready in the feed.", store::plural(done.len(), "episode"))
                } else {
                    format!(
                        "{} of {total} cut. {}",
                        done.len(),
                        failed.join(" ")
                    )
                })
            });
        }
        B_APPROVE => {
            // Apply to the episode the checked reply named, even if the
            // selection has moved on.
            let Some((s, g, cuts)) = with(|ui| ui.pending.take()).flatten() else {
                return;
            };
            with(|ui| set_text(ui.ctl[&ID_REPLY], ""));
            background(
                "Cutting",
                episode_job(s, g, move |st, p, ep| {
                    pipeline::apply_cuts(&SysEnv, st, p, s, ep, cuts)?;
                    Ok(format!("{} is ready in the feed.", ep.title))
                }),
            );
        }
        B_REGEN => {
            let (Some(show), Some(guid)) = (show, guid) else {
                return;
            };
            background(
                "Downloading the original again and checking its hash",
                episode_job(show, guid, move |s, p, ep| {
                    pipeline::regenerate(&SysEnv, s, p, show, ep)?;
                    Ok(format!(
                        "{} rebuilt from the saved cuts and back in the feed.",
                        ep.title
                    ))
                }),
            );
        }
        B_EXPORT => {
            let (Some(show), Some(guid)) = (show, guid) else {
                return;
            };
            // Folder picker first (modal, re-enters the window procedure),
            // starting in the last folder used.
            let last =
                with(|ui| ui.shared.lock().unwrap().conf.folder("export")).unwrap_or_default();
            let Some(picked) = (unsafe { pick_folder(hwnd, &last) }) else {
                return;
            };
            with(|ui| {
                let mut sh = ui.shared.lock().unwrap();
                let _ = sh.conf.set_folder("export", &picked);
                if let Some(h) = ui.ctl.get(&(OPT_BASE + 6)) {
                    set_text(*h, &picked);
                }
                let dir = picked.clone();
                let ep = sh
                    .lib
                    .show(show)
                    .and_then(|s| s.episodes.iter().find(|e| e.guid == guid))
                    .cloned();
                let paths = Paths::new(sh.paths.root.clone());
                drop(sh);
                let msg = match (dir.trim().is_empty(), ep) {
                    (true, _) => "No folder was chosen.".to_string(),
                    (false, Some(ep)) => {
                        match pipeline::export(&paths, show, &ep, Path::new(dir.trim())) {
                            Ok(p) => format!("Saved {}", p.display()),
                            Err(e) => format!("Error: {e}"),
                        }
                    }
                    _ => String::new(),
                };
                status(ui, &msg);
            });
        }
        B_BULK => unsafe { picker::open() },
        B_COPYFEED => {
            with(|ui| {
                let link = get_text(ui.ctl[&ID_FEED]);
                copy_to_clipboard(hwnd, &link);
                status(ui, "Feed link copied. Add it to your podcast app.");
            });
        }
        B_CANCEL => {
            cancel_job();
            with(|ui| status(ui, "Cancelling..."));
        }
        B_TAB_OPT => set_page(PAGE_OPT),
        B_TAB_MAIN => set_page(PAGE_MAIN),
        B_MIN => unsafe {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        },
        B_MAX => unsafe {
            let zoomed = IsZoomed(hwnd).as_bool();
            let _ = ShowWindow(hwnd, if zoomed { SW_RESTORE } else { SW_MAXIMIZE });
        },
        B_CLOSE => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        B_CHANNELS => {
            let info = with(|ui| (ui.channels, ui.ctl[&B_CHANNELS]));
            if let Some((cur, btn)) = info {
                let items = store::Channels::ALL
                    .iter()
                    .map(|c| c.label().to_string())
                    .collect();
                unsafe { open_dropdown(btn, B_CHANNELS, items, cur.label()) };
            }
        }
        B_MODEL => {
            let info = with(|ui| {
                let conf = ui.shared.lock().unwrap().conf.clone();
                ui.models = tools::model_names(&conf, &tools::exe_dir());
                (ui.models.clone(), ui.model.clone(), ui.ctl[&B_MODEL])
            });
            if let Some((models, cur, btn)) = info {
                if !models.is_empty() {
                    unsafe { open_dropdown(btn, B_MODEL, models, &cur) };
                }
            }
            update_buttons();
        }
        B_TOKEN => {
            with(|ui| ui.token_on = !ui.token_on);
            update_buttons();
        }
        B_AUTOQ => {
            with(|ui| ui.autoq_on = !ui.autoq_on);
            update_buttons();
        }
        B_BEEP => {
            with(|ui| ui.beep_on = !ui.beep_on);
            update_buttons();
        }
        B_SILENCE => {
            with(|ui| ui.trim_on = !ui.trim_on);
            update_buttons();
        }
        B_PROMPT_DEFAULT => {
            // Puts the built-in instructions back in the box and saves that,
            // leaving other unsaved Options edits alone.
            with(|ui| {
                set_text(ui.ctl[&ID_PROMPT], &prompt::to_edit_newlines(prompt::DEFAULT_RULES));
                let r = {
                    let mut sh = ui.shared.lock().unwrap();
                    sh.settings.ai_prompt = None;
                    save_json(&sh.paths.settings(), &sh.settings)
                };
                status(
                    ui,
                    &match r {
                        Ok(()) => "AI prompt reverted to the default and saved.".to_string(),
                        Err(e) => format!("Error: {e}"),
                    },
                );
            });
        }
        B_REFRESH_MORE => unsafe {
            // Opens upward from Check for new, so the feed link row stays visible.
            if let Some(h) = with(|ui| ui.ctl[&B_REFRESH]) {
                let mut r = RECT::default();
                let _ = GetWindowRect(h, &mut r);
                let d = DPI.load(std::sync::atomic::Ordering::Relaxed);
                let items: Vec<String> = REFRESH_MENU.iter().map(|s| s.to_string()).collect();
                let height = scale(DROP_ROW, d) * items.len() as i32 + 2;
                open_popup(r.left, r.top - height, scale(QUEUE_MENU_W, d), B_REFRESH_MORE, items, -1);
            }
        },
        B_QNEW => queue_all_new(None),
        B_SAVE => {
            with(|ui| {
                let v: Vec<String> = (0..OPTION_LABELS.len() as i32)
                    .map(|i| get_text(ui.ctl[&(OPT_BASE + i)]).trim().to_string())
                    .collect();
                let mut sh = ui.shared.lock().unwrap();
                let old_bind = (sh.settings.bind.clone(), sh.settings.port);
                let s = &mut sh.settings;
                s.whisper_model = ui.model.clone();
                s.channels = ui.channels;
                s.threads = v[0].parse().unwrap_or(s.threads);
                s.language = v[1].clone();
                s.bind = v[2].clone();
                s.port = v[3].parse().unwrap_or(s.port);
                s.public_host = v[4].clone();
                s.bitrate_k = if v[5].is_empty() || v[5].eq_ignore_ascii_case("auto") {
                    0
                } else {
                    v[5].trim_end_matches(['k', 'K'])
                        .parse::<u32>()
                        .ok()
                        .filter(|b| *b == 0 || (6..=256).contains(b))
                        .unwrap_or(s.bitrate_k)
                };
                s.export_dir = String::new();
                s.require_token = ui.token_on;
                s.beep_on_cut = ui.beep_on;
                s.trim_silence = ui.trim_on;
                s.ai_prompt = prompt::custom_to_store(&get_text(ui.ctl[&ID_PROMPT]));
                let restart = old_bind != (s.bind.clone(), s.port);
                let keep_new = get_text(ui.ctl[&OPT_NEW_ON_ADD]);
                let bulk = get_text(ui.ctl[&OPT_BULK_SIZE]);
                let keep_new = podcast_trim::config::parse_count(&keep_new, 0, podcast_trim::config::NEW_ON_ADD_MAX);
                let bulk = podcast_trim::config::parse_count(&bulk, 1, podcast_trim::config::BULK_SIZE_MAX);
                let r = save_json(&sh.paths.settings(), &sh.settings)
                    .and_then(|_| {
                        sh.conf.update_and_save(|c| {
                            if let Some(n) = keep_new {
                                c.set("episodes", "new-on-add", &n.to_string());
                            }
                            if let Some(n) = bulk {
                                c.set("prompt", "bulk-size", &n.to_string());
                            }
                            c.set("episodes", "queue-after-refresh", if ui.autoq_on { "on" } else { "off" });
                        })
                    })
                    .and_then(|_| sh.conf.set_folder("export", &v[6]));
                let (keep_now, bulk_now) = (sh.conf.new_on_add(), sh.conf.bulk_size());
                drop(sh);
                set_text(ui.ctl[&OPT_NEW_ON_ADD], &keep_now.to_string());
                // A blank box was saved as the default; show the default again.
                let rules = prompt::effective_rules(ui.shared.lock().unwrap().settings.ai_prompt.as_deref());
                set_text(ui.ctl[&ID_PROMPT], &prompt::to_edit_newlines(&rules));
                set_text(ui.ctl[&OPT_BULK_SIZE], &bulk_now.to_string());
                let r = match (r, keep_new, bulk) {
                    (Err(e), ..) => Err(e),
                    (Ok(()), None, _) => Err(format!("NEW on add must be a whole number from 0 to {}; it stays {keep_now}.", podcast_trim::config::NEW_ON_ADD_MAX)),
                    (Ok(()), _, None) => Err(format!("Bulk prompt size must be a whole number from 1 to {}; it stays {bulk_now}.", podcast_trim::config::BULK_SIZE_MAX)),
                    (ok, ..) => ok,
                };
                status(
                    ui,
                    &match (r, restart) {
                        (Err(e), _) if e.starts_with("NEW") || e.starts_with("Bulk") => format!("Options saved, except: {e}"),
                        (Err(e), _) => format!("Error: {e}"),
                        (Ok(()), true) => "Options saved. Restart Podcast Trim to use the new listen address or port.".into(),
                        (Ok(()), false) if ui.shared.lock().unwrap().settings.ai_prompt.is_some() => {
                            "Options saved, with your custom AI prompt.".into()
                        }
                        (Ok(()), false) => "Options saved.".into(),
                    },
                );
            });
            set_page(PAGE_MAIN);
            refresh_lists();
        }
        _ => {}
    }
}

unsafe fn line(dc: HDC, x0: i32, y0: i32, x1: i32, y1: i32) {
    let _ = MoveToEx(dc, x0, y0, None);
    let _ = LineTo(dc, x1, y1);
}

/// 1px bevel: `raised` = light top/left, dark bottom/right.
unsafe fn bevel(dc: HDC, r: &RECT, raised: bool) {
    let (a, b) = if raised { (LIGHT, DARK) } else { (DARK, LIGHT) };
    let pa = CreatePen(PS_SOLID, 1, COLORREF(a));
    let pb = CreatePen(PS_SOLID, 1, COLORREF(b));
    let old = SelectObject(dc, pa);
    line(dc, r.left, r.bottom - 1, r.left, r.top);
    line(dc, r.left, r.top, r.right - 1, r.top);
    SelectObject(dc, pb);
    line(dc, r.right - 1, r.top, r.right - 1, r.bottom - 1);
    line(dc, r.right - 1, r.bottom - 1, r.left - 1, r.bottom - 1);
    SelectObject(dc, old);
    let _ = DeleteObject(pa);
    let _ = DeleteObject(pb);
}

unsafe fn text(
    dc: HDC,
    s: &str,
    r: &mut RECT,
    color: u32,
    flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) {
    // An empty Vec's pointer is a dangling placeholder (0x2); Windows'
    // DrawTextW can read it even with a zero count and crash inside
    // user32. Skip empty labels (the blank "Queue N NEW" link).
    let Some(mut w) = draw_text_units(s) else {
        return;
    };
    let n = w.len() - 1;
    SetTextColor(dc, COLORREF(color));
    SetBkMode(dc, TRANSPARENT);
    DrawTextW(dc, &mut w[..n], r, flags | DT_NOPREFIX);
}

/// UTF-16 for DrawTextW with a trailing NUL kept in the buffer (not in the
/// count), or None when there is nothing to draw.
fn draw_text_units(s: &str) -> Option<Vec<u16>> {
    if s.is_empty() {
        return None;
    }
    let mut w: Vec<u16> = s.encode_utf16().collect();
    w.push(0);
    Some(w)
}

unsafe fn fill(dc: HDC, r: &RECT, color: u32) {
    let b = CreateSolidBrush(COLORREF(color));
    FillRect(dc, r, b);
    let _ = DeleteObject(b);
}

/// Small solid triangle, pointing up or down, centred in `r`.
unsafe fn arrow(dc: HDC, r: &RECT, up: bool, color: u32) {
    let cx = (r.left + r.right) / 2;
    let cy = (r.top + r.bottom) / 2;
    let pen = CreatePen(PS_SOLID, 1, COLORREF(color));
    let old = SelectObject(dc, pen);
    for i in 0..4 {
        let y = if up { cy - 2 + i } else { cy + 1 - i };
        line(dc, cx - i, y, cx + i + 1, y);
    }
    SelectObject(dc, old);
    let _ = DeleteObject(pen);
}

unsafe fn paint(hwnd: HWND) {
    podcast_trim::crash::trace_first_paint();
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(hwnd, &mut ps);
    with(|ui| {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let (cw, ch) = (rc.right * 96 / ui.dpi, rc.bottom * 96 / ui.dpi);
        FillRect(dc, &rc, ui.brush_bg);
        // Window frame: light top/left, dark bottom/right.
        bevel(dc, &rc, true);
        let old = SelectObject(dc, ui.font);
        // Caption: icon and title on the same olive as the body.
        let d = ui.dpi;
        let _ = DrawIconEx(
            dc,
            scale(8, d),
            scale(5, d),
            ui.icon,
            scale(16, d),
            scale(16, d),
            0,
            None,
            DI_NORMAL,
        );
        podcast_trim::crash::trace_once("paint: caption", String::new);
        let mut tr = sr(ui, 30, 2, 400, CAPTION_H - 2);
        text(
            dc,
            "Podcast Trim",
            &mut tr,
            TEXT,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        podcast_trim::crash::trace_once("paint: frames", String::new);
        // Tab sheet.
        let sheet = sr(ui, 14, 52, cw - 28, ch - 52 - 10);
        bevel(dc, &sheet, true);
        let page = ui.page;
        for (i, (r, p, raised)) in ui.frames.iter().enumerate() {
            if *p == page {
                if !*raised {
                    let inner = RECT {
                        left: r.left + 1,
                        top: r.top + 1,
                        right: r.right - 1,
                        bottom: r.bottom - 1,
                    };
                    fill(dc, &inner, if i == ui.feed_frame { BG } else { FIELD });
                }
                bevel(dc, r, *raised);
            }
        }
        if !IsZoomed(hwnd).as_bool() {
            grip(dc, &rc);
        }
        podcast_trim::crash::trace_once("paint: labels", || format!("{} labels", ui.labels.len()));
        for (r, s, p, kind) in &ui.labels {
            if *p != page {
                continue;
            }
            let mut r = *r;
            if *kind == LabelKind::Header {
                fill(dc, &r, BG);
                bevel(dc, &r, true);
                r.left += scale(5, d);
            }
            text(dc, s, &mut r, TEXT, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
        }
        if ui.page == PAGE_OPT {
            let mut r = sr(ui, 566 + cw - WIN_W, 202, 310, 174);
            text(
                dc,
                "NEW on add: how many of a new show's newest episodes are listed as NEW; older ones are listed as OLD. Bulk prompt size: the most episodes in one bulk AI prompt (1 to 20). Queue NEW after Check for new: NEW episodes go into the queue after each check. Those three are also in configuration.conf. Beep at each cut: a short tone at every ad join (off by default). Trim silence: long quiet stretches right after a cut, and dead air at the start or end, are removed too (on by default). Both are saved in settings.json.",
                &mut r,
                DIM,
                DT_LEFT | windows::Win32::Graphics::Gdi::DT_WORDBREAK,
            );
            let mut r = sr(ui, 28, 484 + ch - WIN_H, cw - 56, 30);
            let note = format!(
                "Note: helper programs and ggml models are found next to Podcast Trim.exe, in a folder inside it, or on PATH; configuration.conf can point elsewhere. Feed server: {} (0.0.0.0 reaches your phone; changes need a restart). PC address for phone: blank uses {}. Opus bitrate: Auto, or 6 to 256.",
                ui.server_addr,
                ui.lan.map(|i| i.to_string()).unwrap_or_else(|| "none found".into())
            );
            text(
                dc,
                &note,
                &mut r,
                DIM,
                DT_LEFT | windows::Win32::Graphics::Gdi::DT_WORDBREAK,
            );
        }
        SelectObject(dc, old);
    });
    let _ = EndPaint(hwnd, &ps);
    podcast_trim::crash::trace_once("paint: done", String::new);
}

thread_local! {
    /// Open model list: (items, hovered row, current row).
    static DROP: RefCell<(Vec<String>, i32, i32)> = const { RefCell::new((Vec::new(), -1, -1)) };
    /// Which field the open list belongs to.
    static DROP_OWNER: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

/// Drop-down list under the model field, drawn like the VGUI combo boxes:
/// a dark-edged field-coloured list with a mustard highlight row.
unsafe fn open_dropdown(btn: HWND, owner: i32, items: Vec<String>, current: &str) {
    let mut r = RECT::default();
    let _ = GetWindowRect(btn, &mut r);
    let cur = items
        .iter()
        .position(|m| m.eq_ignore_ascii_case(current))
        .map(|i| i as i32)
        .unwrap_or(-1);
    open_popup(r.left, r.bottom, r.right - r.left, owner, items, cur);
}

/// The same list used as a right-click menu at screen point (x, y), moved
/// up or left if it would go off the monitor.
unsafe fn open_menu(x: i32, y: i32, owner: i32, items: Vec<String>) {
    open_menu_w(x, y, 170, owner, items);
}

/// `open_menu` with a width in 96-DPI pixels.
unsafe fn open_menu_w(x: i32, y: i32, width: i32, owner: i32, items: Vec<String>) {
    let d = DPI.load(std::sync::atomic::Ordering::Relaxed);
    let (w, h) = (scale(width, d), scale(DROP_ROW, d) * items.len() as i32 + 2);
    let (l, t, r, b) = work_area((x, y, 1, 1));
    let x = if x + w > r { (x - w).max(l) } else { x };
    let y = if y + h > b { (y - h).max(t) } else { y };
    open_popup(x, y, w, owner, items, -1);
}

unsafe fn open_popup(x: i32, y: i32, w: i32, owner: i32, items: Vec<String>, cur: i32) {
    DROP_OWNER.with(|o| o.set(owner));
    let d = DPI.load(std::sync::atomic::Ordering::Relaxed);
    let h = scale(DROP_ROW, d) * items.len() as i32 + 2;
    DROP.with(|x| *x.borrow_mut() = (items, cur, cur));
    let instance: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
    let main = HWND(MAIN.load(std::sync::atomic::Ordering::Relaxed) as _);
    let Ok(pop) = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        w!("PodcastTrimDrop"),
        None,
        WS_POPUP,
        x,
        y,
        w,
        h,
        main,
        None,
        instance,
        None,
    ) else {
        return;
    };
    let _ = ShowWindow(pop, SW_SHOWNOACTIVATE);
    windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(pop);
}

unsafe extern "system" fn drop_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let d = DPI.load(std::sync::atomic::Ordering::Relaxed);
    let row = scale(DROP_ROW, d);
    let x = (lp.0 & 0xffff) as i16 as i32;
    let y = ((lp.0 >> 16) & 0xffff) as i16 as i32;
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let inside = x >= 0 && y >= 0 && x < rc.right && y < rc.bottom;
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            fill(dc, &rc, FIELD);
            let old = SelectObject(dc, font());
            DROP.with(|x| {
                let (items, hover, cur) = &*x.borrow();
                for (i, it) in items.iter().enumerate() {
                    let i = i as i32;
                    let r = RECT {
                        left: 1,
                        top: 1 + i * row,
                        right: rc.right - 1,
                        bottom: 1 + (i + 1) * row,
                    };
                    let on = i == *hover;
                    if on {
                        fill(dc, &r, SEL);
                    }
                    let mut tr = RECT {
                        left: r.left + scale(5, d),
                        ..r
                    };
                    let color = if on {
                        rgb(255, 255, 255)
                    } else if i == *cur {
                        TAN
                    } else {
                        TEXT
                    };
                    text(dc, it, &mut tr, color, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
                }
            });
            SelectObject(dc, old);
            // Dark outline on all sides, as on the VGUI menus.
            let p = CreatePen(PS_SOLID, 1, COLORREF(DARK));
            let o = SelectObject(dc, p);
            line(dc, 0, 0, rc.right - 1, 0);
            line(dc, rc.right - 1, 0, rc.right - 1, rc.bottom - 1);
            line(dc, rc.right - 1, rc.bottom - 1, 0, rc.bottom - 1);
            line(dc, 0, rc.bottom - 1, 0, 0);
            SelectObject(dc, o);
            let _ = DeleteObject(p);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let h = if inside { (y - 1) / row } else { -1 };
            let changed = DROP.with(|x| {
                let mut g = x.borrow_mut();
                let c = g.1 != h;
                g.1 = h;
                c
            });
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            let n = DROP.with(|x| x.borrow().0.len()) as i32;
            let pick = if inside { (y - 1) / row } else { -1 };
            if (0..n).contains(&pick) {
                let main = HWND(MAIN.load(std::sync::atomic::Ordering::Relaxed) as _);
                let owner = DROP_OWNER.with(|o| o.get()) as isize;
                let _ = PostMessageW(main, WM_MODEL_PICK, WPARAM(pick as usize), LPARAM(owner));
            }
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == 0x1B => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if HWND(lp.0 as _) != hwnd {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Standard Windows folder picker, starting in `start` if it exists.
unsafe fn pick_folder(owner: HWND, start: &str) -> Option<String> {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
        FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    let dlg: IFileOpenDialog =
        CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    let opts = dlg.GetOptions().ok()?;
    dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
        .ok()?;
    let _ = dlg.SetTitle(w!("Export Opus to folder"));
    // A remembered folder that's gone (unplugged drive) opens at its nearest
    // parent that still exists.
    if let Some(dir) = podcast_trim::config::nearest_existing(start) {
        let ws = wide(&dir.to_string_lossy());
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(ws.as_ptr()), None)
        {
            let _ = dlg.SetFolder(&item);
        }
    }
    dlg.Show(owner).ok()?;
    let item = dlg.GetResult().ok()?;
    let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let out = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as _));
    out
}

/// VGUI resize grip: three light diagonals with dark shadows in the corner.
unsafe fn grip(dc: HDC, rc: &RECT) {
    let (r, b) = (rc.right - 2, rc.bottom - 2);
    let pl = CreatePen(PS_SOLID, 1, COLORREF(LIGHT));
    let pd = CreatePen(PS_SOLID, 1, COLORREF(DARK));
    let old = SelectObject(dc, pl);
    for k in 0..3 {
        let o = 3 + k * 4;
        SelectObject(dc, pl);
        line(dc, r - o, b, r + 1, b - o - 1);
        SelectObject(dc, pd);
        line(dc, r - o + 1, b, r + 1, b - o);
    }
    SelectObject(dc, old);
    let _ = DeleteObject(pl);
    let _ = DeleteObject(pd);
}

/// GoldSource "Loading..." bar: sunken olive track, discrete khaki blocks.
unsafe extern "system" fn progress_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            fill(dc, &rc, FIELD);
            bevel(dc, &rc, false);
            let d = DPI.load(std::sync::atomic::Ordering::Relaxed);
            let (inset, bw, gap) = (scale(4, d), scale(8, d), scale(4, d));
            let frac = PROGRESS.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0;
            let (_, on) = podcast_trim::progress::blocks(rc.right - 2 * inset, bw, gap, frac);
            for i in 0..on {
                let x = inset + i * (bw + gap);
                let blk = RECT {
                    left: x,
                    top: inset,
                    right: x + bw,
                    bottom: rc.bottom - inset,
                };
                fill(dc, &blk, TAN);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn draw_list_item(dis: &DRAWITEMSTRUCT) {
    if dis.itemID == u32::MAX {
        return;
    }
    let dc = dis.hDC;
    let r = dis.rcItem;
    let sel = (dis.itemState.0 & ODS_SELECTED.0) != 0;
    let n = SendMessageW(
        dis.hwndItem,
        LB_GETTEXTLEN,
        WPARAM(dis.itemID as usize),
        LPARAM(0),
    )
    .0
    .max(0) as usize;
    let mut buf = vec![0u16; n + 1];
    SendMessageW(
        dis.hwndItem,
        LB_GETTEXT,
        WPARAM(dis.itemID as usize),
        LPARAM(buf.as_mut_ptr() as isize),
    );
    let label = String::from_utf16_lossy(&buf[..n]);
    let dim = SendMessageW(dis.hwndItem, LB_GETITEMDATA, WPARAM(dis.itemID as usize), LPARAM(0)).0 == 1;
    podcast_trim::crash::trace_once(
        &format!("draw list item ctl={} dim={dim} sel={sel}", dis.CtlID),
        || format!("row {} ({} chars)", dis.itemID, n),
    );
    let brush = CreateSolidBrush(COLORREF(if sel { SEL } else { FIELD }));
    FillRect(dc, &r, brush);
    let _ = DeleteObject(brush);
    {
        let old = SelectObject(dc, font());
        let mut tr = r;
        tr.left += 4;
        text(
            dc,
            &label,
            &mut tr,
            match (sel, dim) {
                (true, _) => rgb(255, 255, 255),
                (false, true) => DIM,
                (false, false) => TEXT,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | windows::Win32::Graphics::Gdi::DT_END_ELLIPSIS,
        );
        SelectObject(dc, old);
    }
}

unsafe fn draw_button(dis: &DRAWITEMSTRUCT) {
    let dc = dis.hDC;
    let r = dis.rcItem;
    let pressed = (dis.itemState.0 & ODS_SELECTED.0) != 0;
    let disabled = (dis.itemState.0 & ODS_DISABLED.0) != 0;
    let id = dis.CtlID as i32;
    let d = DPI.load(std::sync::atomic::Ordering::Relaxed);
    fill(dc, &r, BG);
    let old = SelectObject(dc, font());
    let n = GetWindowTextLengthW(dis.hwndItem);
    let mut buf = vec![0u16; n as usize + 1];
    let got = GetWindowTextW(dis.hwndItem, &mut buf);
    let label = String::from_utf16_lossy(&buf[..got.max(0) as usize]);
    podcast_trim::crash::trace_once(&format!("draw button {id}"), || {
        format!("{} chars, disabled={disabled}", label.chars().count())
    });
    let flags = DT_LEFT | DT_SINGLELINE | DT_VCENTER;
    match id {
        B_MIN | B_MAX | B_CLOSE => {
            bevel(dc, &r, !pressed);
            let pen = CreatePen(PS_SOLID, 1, COLORREF(LIGHT));
            let o = SelectObject(dc, pen);
            let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            if id == B_MIN {
                for k in 0..2 {
                    line(dc, cx - 4, cy + 3 + k, cx + 3, cy + 3 + k);
                }
            } else if id == B_MAX {
                // A box with a thick top; two overlapping boxes when maximized.
                let zoomed = IsZoomed(GetParent(dis.hwndItem).unwrap_or_default()).as_bool();
                let boxed = |l: i32, t: i32, w: i32, h: i32| {
                    line(dc, l, t, l + w, t);
                    line(dc, l, t + 1, l + w, t + 1);
                    line(dc, l, t, l, t + h);
                    line(dc, l + w - 1, t, l + w - 1, t + h);
                    line(dc, l, t + h - 1, l + w, t + h - 1);
                };
                if zoomed {
                    boxed(cx - 2, cy - 5, 7, 6);
                    fill(
                        dc,
                        &RECT {
                            left: cx - 5,
                            top: cy - 2,
                            right: cx + 2,
                            bottom: cy + 4,
                        },
                        BG,
                    );
                    boxed(cx - 5, cy - 2, 7, 6);
                } else {
                    boxed(cx - 4, cy - 4, 9, 8);
                }
            } else {
                for k in 0..2 {
                    line(dc, cx - 4 + k, cy - 4, cx + 4 + k, cy + 4);
                    line(dc, cx + 3 + k, cy - 4, cx - 5 + k, cy + 4);
                }
            }
            SelectObject(dc, o);
            let _ = DeleteObject(pen);
        }
        B_TAB_MAIN | B_TAB_OPT => {
            let active = with(|ui| ui.page)
                .map(|p| (id == B_TAB_MAIN && p == PAGE_MAIN) || (id == B_TAB_OPT && p == PAGE_OPT))
                .unwrap_or(id == B_TAB_MAIN);
            // Raised on three sides; the active tab joins the sheet below it.
            let mut t = r;
            if !active {
                t.top += scale(2, d);
            }
            let tab = RECT {
                bottom: r.bottom + 2,
                ..t
            };
            bevel(dc, &tab, true);
            if !active {
                let p = CreatePen(PS_SOLID, 1, COLORREF(LIGHT));
                let o = SelectObject(dc, p);
                line(dc, r.left, r.bottom - 1, r.right, r.bottom - 1);
                SelectObject(dc, o);
                let _ = DeleteObject(p);
            }
            let mut tr = t;
            tr.left += scale(6, d);
            text(dc, &label, &mut tr, if active { TAN } else { TEXT }, flags);
        }
        B_QNEW => {
            // A plain tan link on the header bar; nothing when there is no NEW.
            let hot = pressed && !disabled;
            let mut tr = r;
            tr.right -= scale(4, d);
            text(dc, &label, &mut tr, if hot { rgb(255, 255, 255) } else { TAN }, windows::Win32::Graphics::Gdi::DT_RIGHT | DT_SINGLELINE | DT_VCENTER);
        }
        B_REFRESH_MORE => {
            bevel(dc, &r, !pressed);
            let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2 + 1);
            let p = CreatePen(PS_SOLID, 1, COLORREF(if disabled { DIM } else { TEXT }));
            let o = SelectObject(dc, p);
            for i in 0..3 {
                line(dc, cx - 2 + i, cy - 1 + i, cx + 3 - i, cy - 1 + i);
            }
            SelectObject(dc, o);
            let _ = DeleteObject(p);
        }
        B_TOKEN | B_AUTOQ | B_BEEP | B_SILENCE => {
            let on = GetWindowLongPtrW(dis.hwndItem, GWLP_USERDATA) != 0;
            let s = scale(13, d);
            let bx = RECT {
                left: r.left,
                top: (r.top + r.bottom - s) / 2,
                right: r.left + s,
                bottom: (r.top + r.bottom + s) / 2,
            };
            fill(dc, &bx, FIELD);
            bevel(dc, &bx, false);
            if on {
                let p = CreatePen(PS_SOLID, 1, COLORREF(TEXT));
                let o = SelectObject(dc, p);
                for k in 0..2 {
                    line(dc, bx.left + 3, bx.top + 5 + k, bx.left + 5, bx.top + 7 + k);
                    line(
                        dc,
                        bx.left + 5,
                        bx.top + 7 + k,
                        bx.left + 10,
                        bx.top + 2 + k,
                    );
                }
                SelectObject(dc, o);
                let _ = DeleteObject(p);
            }
            let mut tr = r;
            tr.left += s + scale(7, d);
            text(
                dc,
                &label,
                &mut tr,
                if disabled {
                    DIM
                } else if on {
                    TAN
                } else {
                    TEXT
                },
                flags,
            );
        }
        B_MODEL | B_CHANNELS => {
            // Looks like a VGUI drop-down: sunken field with a small arrow.
            fill(dc, &r, FIELD);
            bevel(dc, &r, false);
            let mut tr = r;
            tr.left += scale(5, d);
            tr.right -= scale(20, d);
            text(
                dc,
                &label,
                &mut tr,
                TEXT,
                flags | windows::Win32::Graphics::Gdi::DT_END_ELLIPSIS,
            );
            let a = RECT {
                left: r.right - scale(18, d),
                ..r
            };
            // Small 5x3 arrow straight on the field, as in the HLDS combo boxes.
            let (cx, cy) = ((a.left + a.right) / 2, (a.top + a.bottom) / 2);
            let p = CreatePen(PS_SOLID, 1, COLORREF(DISABLED_TEXT));
            let o = SelectObject(dc, p);
            for i in 0..3 {
                line(dc, cx - 2 + i, cy - 1 + i, cx + 3 - i, cy - 1 + i);
            }
            SelectObject(dc, o);
            let _ = DeleteObject(p);
        }
        _ => {
            // Focused (default) button: black outline around the bevel.
            let focus = (dis.itemState.0 & ODS_FOCUS.0) != 0 && !disabled;
            let mut br = r;
            if focus {
                let p = CreatePen(PS_SOLID, 1, COLORREF(BLACK));
                let o = SelectObject(dc, p);
                line(dc, r.left, r.top, r.right - 1, r.top);
                line(dc, r.right - 1, r.top, r.right - 1, r.bottom - 1);
                line(dc, r.right - 1, r.bottom - 1, r.left, r.bottom - 1);
                line(dc, r.left, r.bottom - 1, r.left, r.top);
                SelectObject(dc, o);
                let _ = DeleteObject(p);
                br = RECT {
                    left: r.left + 1,
                    top: r.top + 1,
                    right: r.right - 1,
                    bottom: r.bottom - 1,
                };
            }
            bevel(dc, &br, !pressed);
            let mut tr = r;
            tr.left += scale(6, d);
            if pressed {
                tr.left += 1;
                tr.top += 2;
            }
            text(
                dc,
                &label,
                &mut tr,
                if disabled { DIM } else { TEXT },
                flags,
            );
        }
    }
    SelectObject(dc, old);
    podcast_trim::crash::trace_once(&format!("draw button {id} done"), String::new);
}

/// Parent that hides a list's or edit's own scroll bar; forwards everything
/// the main window needs (commands, owner-draw, colours).
unsafe extern "system" fn clip_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND | WM_DRAWITEM | WM_MEASUREITEM | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX
        | WM_CTLCOLORSTATIC => {
            let main = GetAncestor(hwnd, GA_ROOT);
            if main.0 as isize != MAIN.load(std::sync::atomic::Ordering::Relaxed) {
                // A list in the bulk prompt picker.
                return SendMessageW(main, msg, wp, lp);
            }
            wndproc(main, msg, wp, lp)
        }
        WM_ERASEBKGND => {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            fill(HDC(wp.0 as _), &rc, FIELD);
            LRESULT(1)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let msg = get_text(hwnd);
            if !msg.is_empty() {
                let d = DPI.load(std::sync::atomic::Ordering::Relaxed);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                fill(dc, &rc, FIELD);
                rc.left += scale(5, d);
                rc.top += scale(4, d);
                rc.right -= scale(5, d);
                let old = SelectObject(dc, font());
                text(
                    dc,
                    &msg,
                    &mut rc,
                    TEXT,
                    DT_LEFT | windows::Win32::Graphics::Gdi::DT_WORDBREAK,
                );
                SelectObject(dc, old);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

thread_local! {
    /// Scroll bar being dragged: (bar, pixel offset of the grab inside the thumb).
    static DRAG: std::cell::Cell<Option<(isize, i32)>> = const { std::cell::Cell::new(None) };
    static LAST: RefCell<HashMap<isize, (i32, i32, u32, i32)>> = RefCell::new(HashMap::new());
}

fn scroll_target(bar: HWND) -> HWND {
    HWND(unsafe { GetWindowLongPtrW(bar, GWLP_USERDATA) } as _)
}

unsafe fn scroll_info(target: HWND) -> SCROLLINFO {
    let mut si = SCROLLINFO {
        cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
        fMask: SIF_ALL,
        ..Default::default()
    };
    let _ = GetScrollInfo(target, SB_VERT, &mut si);
    si
}

/// (track top, track bottom, thumb top, thumb bottom) in bar pixels.
fn thumb_geometry(si: &SCROLLINFO, h: i32, btn: i32) -> (i32, i32, i32, i32) {
    let (t0, t1) = (btn, (h - btn).max(btn));
    let track = t1 - t0;
    let range = (si.nMax - si.nMin + 1).max(1);
    let page = (si.nPage as i32).clamp(0, range);
    if page == 0 || page >= range {
        return (t0, t1, t0, t1);
    }
    let size = (track * page / range).max(btn.min(track));
    let span = (range - page).max(1);
    let top = t0 + (track - size) * (si.nPos - si.nMin).clamp(0, span) / span;
    (t0, t1, top, top + size)
}

unsafe extern "system" fn scroll_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let btn = rc.right;
    let y = ((lp.0 >> 16) & 0xffff) as i16 as i32;
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let si = scroll_info(scroll_target(hwnd));
            // Lighter track with a dark left edge and a light right edge.
            fill(dc, &rc, TRACK);
            let pd = CreatePen(PS_SOLID, 1, COLORREF(DARK));
            let pl = CreatePen(PS_SOLID, 1, COLORREF(LIGHT));
            let o = SelectObject(dc, pd);
            line(dc, 0, 0, 0, rc.bottom);
            SelectObject(dc, pl);
            line(dc, rc.right - 1, 0, rc.right - 1, rc.bottom);
            SelectObject(dc, o);
            let _ = DeleteObject(pd);
            let _ = DeleteObject(pl);
            let up = RECT {
                left: 0,
                top: 0,
                right: btn,
                bottom: btn,
            };
            let down = RECT {
                left: 0,
                top: rc.bottom - btn,
                right: btn,
                bottom: rc.bottom,
            };
            for (b, u) in [(up, true), (down, false)] {
                fill(dc, &b, BG);
                bevel(dc, &b, true);
                arrow(dc, &b, u, TEXT);
            }
            let (_, _, a, z) = thumb_geometry(&si, rc.bottom, btn);
            if z - a < rc.bottom - 2 * btn {
                let th = RECT {
                    left: 0,
                    top: a,
                    right: btn,
                    bottom: z,
                };
                fill(dc, &th, BG);
                bevel(dc, &th, true);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_TIMER => {
            let si = scroll_info(scroll_target(hwnd));
            let key = hwnd.0 as isize;
            let now = (si.nMin, si.nMax, si.nPage, si.nPos);
            let changed = LAST.with(|l| l.borrow_mut().insert(key, now) != Some(now));
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let target = scroll_target(hwnd);
            let si = scroll_info(target);
            let (_, _, a, z) = thumb_geometry(&si, rc.bottom, btn);
            let code = if y < btn {
                SB_LINEUP
            } else if y >= rc.bottom - btn {
                SB_LINEDOWN
            } else if y < a {
                SB_PAGEUP
            } else if y >= z {
                SB_PAGEDOWN
            } else {
                DRAG.with(|d| d.set(Some((hwnd.0 as isize, y - a))));
                windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd);
                return LRESULT(0);
            };
            SendMessageW(target, WM_VSCROLL, WPARAM(code.0 as usize), LPARAM(0));
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some((h, off)) = DRAG.with(|d| d.get()) {
                if h == hwnd.0 as isize {
                    let target = scroll_target(hwnd);
                    let si = scroll_info(target);
                    let (t0, t1, a, z) = thumb_geometry(&si, rc.bottom, btn);
                    let free = (t1 - t0 - (z - a)).max(1);
                    let span = (si.nMax - si.nMin + 1 - si.nPage as i32).max(0);
                    let pos = si.nMin + ((y - off - t0).clamp(0, free) * span + free / 2) / free;
                    let w = (SB_THUMBTRACK.0 as usize) | ((pos as usize & 0xffff) << 16);
                    SendMessageW(target, WM_VSCROLL, WPARAM(w), LPARAM(0));
                    let w = (SB_THUMBPOSITION.0 as usize) | ((pos as usize & 0xffff) << 16);
                    SendMessageW(target, WM_VSCROLL, WPARAM(w), LPARAM(0));
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if DRAG.with(|d| d.take()).is_some() {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                SendMessageW(
                    scroll_target(hwnd),
                    WM_VSCROLL,
                    WPARAM(SB_ENDSCROLL.0 as usize),
                    LPARAM(0),
                );
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => {
            let mut pt = windows::Win32::Foundation::POINT {
                x: (lp.0 & 0xffff) as i16 as i32,
                y: ((lp.0 >> 16) & 0xffff) as i16 as i32,
            };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
            let cap = scale(CAPTION_H, DPI.load(std::sync::atomic::Ordering::Relaxed));
            if pt.y >= 0 && pt.y < cap {
                return LRESULT(HTCAPTION as isize);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Resize hit test for a borderless window `w`x`h`: `edge`-wide borders and
/// a `corner`-sized bottom-right grip. 0 means not on an edge.
fn edge_hit(x: i32, y: i32, w: i32, h: i32, edge: i32, corner: i32) -> u32 {
    if x >= w - corner && y >= h - corner {
        return HTBOTTOMRIGHT;
    }
    let (l, r, t, b) = (x < edge, x >= w - edge, y < edge, y >= h - edge);
    match (l, r, t, b) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, ..) => HTLEFT,
        (_, true, ..) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (.., true) => HTBOTTOM,
        _ => 0,
    }
}

/// Note the window's rect while it is neither maximized nor minimized.
fn remember_normal(hwnd: HWND) {
    unsafe {
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return;
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_ok() {
            *NORMAL.lock().unwrap() = (r.left, r.top, r.right - r.left, r.bottom - r.top);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => {
            let mut pt = windows::Win32::Foundation::POINT {
                x: (lp.0 & 0xffff) as i16 as i32,
                y: ((lp.0 >> 16) & 0xffff) as i16 as i32,
            };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
            let d = DPI.load(std::sync::atomic::Ordering::Relaxed);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            if !IsZoomed(hwnd).as_bool() {
                let hit = edge_hit(pt.x, pt.y, rc.right, rc.bottom, scale(5, d), scale(16, d));
                if hit != 0 {
                    return LRESULT(hit as isize);
                }
            }
            if pt.y >= 0 && pt.y < scale(CAPTION_H, d) {
                return LRESULT(HTCAPTION as isize);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_NCCALCSIZE => {
            podcast_trim::crash::trace_first_nccalcsize();
            // No system frame: the client area is the whole window (the
            // first RECT of either form of lParam). A maximized window hangs
            // over the work area by the frame size; clip the client to the
            // overlap with that work area so the app fills the screen down
            // to the taskbar and does not paint into the overhang.
            let rect = if wp.0 != 0 {
                &mut (*(lp.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0]
            } else {
                &mut *(lp.0 as *mut RECT)
            };
            if IsZoomed(hwnd).as_bool() {
                if let Some((_, work)) = monitor_work(hwnd) {
                    let c = winstate::maximized_client(
                        (rect.left, rect.top, rect.right, rect.bottom),
                        (work.left, work.top, work.right, work.bottom),
                    );
                    if c.2 > c.0 && c.3 > c.1 {
                        *rect = RECT {
                            left: c.0,
                            top: c.1,
                            right: c.2,
                            bottom: c.3,
                        };
                    }
                }
            }
            LRESULT(0)
        }
        WM_NCACTIVATE => LRESULT(1),
        WM_MOVE | WM_EXITSIZEMOVE => {
            remember_normal(hwnd);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_GETMINMAXINFO => {
            let d = DPI.load(std::sync::atomic::Ordering::Relaxed);
            let mm = &mut *(lp.0 as *mut MINMAXINFO);
            mm.ptMinTrackSize.x = scale(WIN_W, d);
            mm.ptMinTrackSize.y = scale(WIN_H, d);
            // Defaults are for the primary monitor and a system caption
            // this window does not have, which leaves a gap at the bottom
            // when maximized. Size it to this monitor's work area, plus
            // the hanging resize frame Windows expects.
            if let Some((mon, work)) = monitor_work(hwnd) {
                let (x, y, w, h) = winstate::maximized(
                    (work.left, work.top, work.right, work.bottom),
                    (mon.left, mon.top, mon.right, mon.bottom),
                    frame_border(),
                );
                mm.ptMaxPosition.x = x;
                mm.ptMaxPosition.y = y;
                mm.ptMaxSize.x = w;
                mm.ptMaxSize.y = h;
            }
            LRESULT(0)
        }
        WM_SIZE => {
            podcast_trim::crash::trace_first_size();
            if wp.0 as u32 != SIZE_MINIMIZED {
                remember_normal(hwnd);
                layout();
                if let Some(b) = with(|ui| ui.ctl.get(&B_MAX).copied()).flatten() {
                    let _ = InvalidateRect(b, None, false);
                }
            }
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            if show_menu(lp) {
                return LRESULT(0);
            }
            episode_menu(lp);
            LRESULT(0)
        }
        WM_MODEL_PICK if lp.0 as i32 == ID_EPS => {
            seen_menu_pick(wp.0);
            LRESULT(0)
        }
        WM_MODEL_PICK if lp.0 as i32 == B_REFRESH_MORE => {
            match wp.0 {
                0 => check_for_new(false),
                1 => check_for_new(true),
                _ => {}
            }
            LRESULT(0)
        }
        WM_MODEL_PICK if lp.0 as i32 == ID_SHOWS => {
            let show = with(|ui| selected(ui, ID_SHOWS).and_then(|i| ui.show_ids.get(i).copied())).flatten();
            match wp.0 {
                0 if show.is_some() => queue_all_new(show),
                1 => check_for_new(true),
                _ => {}
            }
            LRESULT(0)
        }
        WM_MODEL_PICK => {
            with(|ui| {
                if lp.0 as i32 == B_CHANNELS {
                    if let Some(c) = store::Channels::ALL.get(wp.0) {
                        ui.channels = *c;
                    }
                } else if let Some(m) = ui.models.get(wp.0) {
                    ui.model = m.clone();
                }
            });
            update_buttons();
            LRESULT(0)
        }
        WM_PROGRESS => {
            let pct = PROGRESS.load(std::sync::atomic::Ordering::Relaxed);
            let stage = STAGE.lock().unwrap().clone();
            with(|ui| unsafe {
                if ui.busy && !cancelled() && !stage.is_empty() {
                    let line = ui
                        .shared
                        .lock()
                        .unwrap()
                        .queue
                        .status_line(&stage, (pct / 10) as u32)
                        .unwrap_or_else(|| format!("{stage}... {}%", pct / 10));
                    status(ui, &line);
                }
                let _ = InvalidateRect(ui.ctl[&ID_PROGRESS], None, false);
            });
            LRESULT(0)
        }
        WM_MEASUREITEM => {
            let mis = &mut *(lp.0 as *mut windows::Win32::UI::Controls::MEASUREITEMSTRUCT);
            mis.itemHeight = scale(18, DPI.load(std::sync::atomic::Ordering::Relaxed)) as u32;
            LRESULT(1)
        }
        WM_DRAWITEM => {
            let dis = &*(lp.0 as *const DRAWITEMSTRUCT);
            if dis.CtlType == windows::Win32::UI::Controls::ODT_LISTBOX {
                draw_list_item(dis);
            } else {
                draw_button(dis);
            }
            LRESULT(1)
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORSTATIC => {
            let dc = HDC(wp.0 as _);
            let is_status = lp.0 == STATUS.load(std::sync::atomic::Ordering::Relaxed);
            if lp.0 == FEED.load(std::sync::atomic::Ordering::Relaxed) {
                SetTextColor(dc, COLORREF(DISABLED_TEXT));
                SetBkColor(dc, COLORREF(BG));
                return LRESULT(BRUSH_BG.load(std::sync::atomic::Ordering::Relaxed));
            }
            SetTextColor(dc, COLORREF(TEXT));
            if is_status {
                SetBkColor(dc, COLORREF(BG));
                return LRESULT(BRUSH_BG.load(std::sync::atomic::Ordering::Relaxed));
            }
            SetBkColor(dc, COLORREF(FIELD));
            LRESULT(BRUSH_FIELD.load(std::sync::atomic::Ordering::Relaxed))
        }
        WM_COMMAND => {
            let id = (wp.0 & 0xffff) as i32;
            let code = ((wp.0 >> 16) & 0xffff) as u32;
            if code == BN_CLICKED && id >= 200 || code == LBN_SELCHANGE {
                on_command(id, code);
            }
            LRESULT(0)
        }
        WM_REFRESH => {
            if wp.0 == 1 {
                with(|ui| unsafe {
                    ui.busy = false;
                    let _ = InvalidateRect(ui.ctl[&ID_PROGRESS], None, false);
                });
            }
            refresh_lists();
            let ask = AUTOQUEUE_ASK.lock().unwrap().take();
            if let Some(only) = ask {
                queue_all_new(only);
            }
            if wp.0 == 1 {
                let again = with(|ui| {
                    !ui.busy
                        && !ui.queue_preview
                        && ui.shared.lock().unwrap().queue.pending_count() > 0
                })
                .unwrap_or(false);
                if again {
                    start_queue();
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            save_window_state(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::draw_text_units;

    /// Regression: the blank "Queue N NEW" link (every NEW already queued)
    /// handed DrawTextW an empty slice whose pointer is a dangling 0x2,
    /// which crashed inside user32 on Windows at the first paint.
    #[test]
    fn empty_label_is_not_drawn() {
        assert!(draw_text_units("").is_none());
    }

    #[test]
    fn label_buffer_is_nul_terminated_outside_the_count() {
        let w = draw_text_units("Queue 5 NEW").unwrap();
        assert_eq!(w.last(), Some(&0));
        assert_eq!(String::from_utf16(&w[..w.len() - 1]).unwrap(), "Queue 5 NEW");
    }
}
