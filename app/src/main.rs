use serde::Serialize;
use serde_json::Value;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

macro_rules! log {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), "mixpilot: {}", format_args!($($t)*));
    }};
}

mod hotkey;

fn env_dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(fallback))
}

fn config_path() -> PathBuf {
    env_dir("XDG_CONFIG_HOME", ".config").join("mixpilot").join("config.json")
}

/// The core holds an exclusive flock on this file while it runs.
fn core_running() -> bool {
    let Ok(f) = std::fs::OpenOptions::new().read(true).open(runtime_dir().join("mixpilot.lock")) else { return false };
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) != 0 }
}

/// Development tree: app/target/release/mixpilot -> core/target/release/mixpilot-core. Only from
/// there; inside an AppImage mount ../../.. is /tmp, where anyone can put a binary.
fn dev_core(exe_dir: &std::path::Path) -> Option<PathBuf> {
    exe_dir.ends_with("app/target/release").then(|| exe_dir.join("../../../core/target/release/mixpilot-core"))
}

fn core_binary() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    [
        cfg!(debug_assertions).then(|| std::env::var_os("MIXPILOT_CORE").map(PathBuf::from)).flatten(),
        Some(exe_dir.join("mixpilot-core")),
        // before /usr/lib: an installed core of another version would be replaced on every window open
        dev_core(&exe_dir),
        Some(PathBuf::from("/usr/lib/mixpilot/mixpilot-core")),
    ]
    .into_iter()
    .flatten()
    .find(|p| p.is_file())
}

/// Must match STATE_PROTO in the core.
const STATE_PROTO: u64 = 10;

fn age(path: &std::path::Path) -> Option<std::time::Duration> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()?.elapsed().ok()
}

/// A running core rewrites state.json at least once a second. The protocol it speaks, if it wrote
/// within 2 s.
fn fresh_proto() -> Option<u64> {
    let path = runtime_dir().join("mixpilot").join("state.json");
    if age(&path)? > std::time::Duration::from_secs(2) {
        return None;
    }
    let v: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    Some(v.get("proto").and_then(Value::as_u64).unwrap_or(0))
}

/// A core still starting or a busy machine can leave the state a few seconds old, that is no reason
/// to cut the audio; the lock is rewritten when a core starts.
fn core_hung() -> bool {
    let quiet = |name: &str| age(&runtime_dir().join(name)).is_none_or(|a| a > std::time::Duration::from_secs(10));
    core_running() && quiet("mixpilot.lock") && quiet("mixpilot/state.json")
}

/// A core that speaks another protocol is an older version (after an update), one that has written
/// nothing for 10 s is hung. Either is stopped by PID so a current one can take over.
fn replace_stale_core() {
    // Once per app run at most: if the only core binary around speaks another protocol, replacing it
    // again on every window open would cut the audio each time.
    static REPLACED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !core_running() {
        return;
    }
    let mut other = false;
    for _ in 0..30 {
        match fresh_proto() {
            Some(p) if p == STATE_PROTO => return,
            Some(_) => {
                other = true;
                break;
            }
            None => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
    let keep = if other { REPLACED.swap(true, std::sync::atomic::Ordering::Relaxed) } else { !core_hung() };
    if keep {
        return;
    }
    log!("replacing an older or hung core");
    stop_core();
}

/// The core of this session: every published core writes its PID into this session's lock.
fn core_pid() -> Option<i32> {
    let is_core = |pid: &i32| std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "mixpilot-core");
    std::fs::read_to_string(runtime_dir().join("mixpilot.lock")).ok().and_then(|s| s.trim().parse().ok()).filter(|p| core_running() && is_core(p))
}

// ensure_core runs off the main thread and the watchdog has its own; two starts at once would race
// for the log and the lock. Quitting holds it too, so no start slips in after the core was stopped.
static STARTING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

static QUITTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The tray icon exists; whether a host shows it is a separate question (tray_available).
static TRAY_BUILT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Starts the audio core detached, so it keeps running after the window is closed.
fn start_core() -> Result<(), String> {
    let _start = lock(&STARTING);
    if QUITTING.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    replace_stale_core();
    if core_running() {
        return Ok(());
    }
    let bin = core_binary().ok_or("Audio-Kern nicht gefunden")?;
    let log = open_log(&env_dir("XDG_STATE_HOME", ".local/state").join("mixpilot")).map_err(|e| e.to_string())?;
    let mut child = Command::new(bin)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log)
        .process_group(0)
        .spawn()
        .map_err(|e| e.to_string())?;
    // keep the start lock until the core holds its own, or the next caller would start a second one
    for _ in 0..50 {
        if core_running() || !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // reap it if it exits while the window is open, so no zombie is left
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn open_log(log_dir: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(log_dir)?;
    let _ = std::fs::set_permissions(log_dir, std::fs::Permissions::from_mode(0o700));
    rotate_log(log_dir);
    // appended, so the last words of a crashed core survive the watchdog's next attempts
    let log = std::fs::OpenOptions::new().create(true).append(true).open(log_dir.join("core.log"))?;
    let _ = log.set_permissions(std::fs::Permissions::from_mode(0o600));
    Ok(log)
}

/// Copy and truncate instead of rename: a running core keeps writing to the same file, appending.
fn rotate_log(log_dir: &std::path::Path) {
    let log_path = log_dir.join("core.log");
    if std::fs::metadata(&log_path).is_ok_and(|m| m.len() > 256 * 1024)
        && std::fs::copy(&log_path, log_dir.join("core.log.1")).is_ok()
    {
        let _ = std::fs::OpenOptions::new().write(true).open(&log_path).and_then(|f| f.set_len(0));
    }
}

/// The core ends itself when PipeWire goes away (a restart, an update, a crash) or a channel fails,
/// and nothing else would bring it back; a hung one is replaced, also with the window closed. Waits
/// longer each time it dies young, so a system without PipeWire or a snap without its permissions is
/// not hammered.
fn watch_core() {
    std::thread::spawn(|| {
        let mut delay = Duration::from_secs(2);
        let mut last = Instant::now();
        // after a suspend the state is hours old until the core's next write; only two checks in a row count
        let mut was_hung = false;
        loop {
            std::thread::sleep(Duration::from_secs(2));
            rotate_log(&env_dir("XDG_STATE_HOME", ".local/state").join("mixpilot"));
            let now_hung = core_hung();
            let hung = now_hung && was_hung;
            was_hung = now_hung;
            if core_running() && !hung {
                if last.elapsed() > Duration::from_secs(60) {
                    delay = Duration::from_secs(2);
                }
            } else if last.elapsed() >= delay {
                log!("audio core {}, starting it again", if hung { "hung" } else { "not running" });
                if let Err(e) = start_core() {
                    log!("{e}");
                }
                last = Instant::now();
                delay = (delay * 2).min(Duration::from_secs(60));
            }
        }
    });
}

/// Even `async` commands run on a Tokio worker; anything that waits on a process goes to the blocking pool.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())
}

#[tauri::command]
fn core_status() -> bool {
    core_running()
}

#[tauri::command(async)]
fn ensure_core() -> Result<(), String> {
    start_core()
}

#[tauri::command]
fn get_config() -> Result<Value, String> {
    let text = std::fs::read_to_string(config_path()).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if v.is_object() { Ok(v) } else { Err("config is not a JSON object".into()) }
}

// The window, the tray and the push-to-mute thread all write the same file.
static CONFIG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Read-modify-write for the tray menu toggles and the push-to-mute key.
fn update_config(f: impl FnOnce(&mut Value)) -> Result<(), String> {
    let _lock = lock(&CONFIG_LOCK);
    let mut cfg = get_config()?;
    f(&mut cfg);
    write_config(&cfg)?;
    if let Some(sync) = TRAY_SYNC.get() {
        sync(&cfg);
    }
    Ok(())
}

/// Autopilot and the microphone mute change only through `update_config`, so the tray follows from
/// there instead of reading the file every second.
type ConfigHook = Box<dyn Fn(&Value) + Send + Sync>;
static TRAY_SYNC: std::sync::OnceLock<ConfigHook> = std::sync::OnceLock::new();

/// The window sends its whole copy. The microphone mute (tray, push-to-mute key) and Autopilot (tray,
/// `set_auto`) are written elsewhere, so the value on disk wins over a copy that may be a second old.
#[tauri::command]
fn set_config(mut cfg: Value) -> Result<(), String> {
    if !cfg.is_object() {
        return Err("config must be a JSON object".into());
    }
    let _lock = lock(&CONFIG_LOCK);
    keep_from_disk(&mut cfg, get_config().ok().as_ref());
    write_config(&cfg)?;
    if let Some(sync) = TRAY_SYNC.get() {
        sync(&cfg);
    }
    Ok(())
}

/// The core's note about a replaced broken file stays until the window has shown it and sends null.
fn keep_from_disk(cfg: &mut Value, disk: Option<&Value>) {
    if let Some(auto) = disk.and_then(|c| c.get("auto")).cloned() {
        cfg["auto"] = auto;
    }
    if let Some(mute) = disk.and_then(|c| c.pointer("/mic/mute")).cloned()
        && cfg["mic"].is_object()
    {
        cfg["mic"]["mute"] = mute;
    }
    match cfg.get("config_reset") {
        None => {
            if let Some(note) = disk.and_then(|c| c.get("config_reset")).cloned() {
                cfg["config_reset"] = note;
            }
        }
        Some(Value::Null) => {
            cfg.as_object_mut().map(|o| o.remove("config_reset"));
        }
        Some(_) => {}
    }
}

fn restore_held_eq(cfg: &mut Value) -> bool {
    let Some(held) = cfg.as_object_mut().and_then(|o| o.remove("eq_held")) else { return false };
    if let (Some(p), Some(g)) = (held["p"].as_str(), held["g"].as_array())
        && g.len() == 10
        && g.iter().all(Value::is_number)
    {
        let slot = if cfg["eq_presets"].get(p).is_some() { "eq_presets" } else { "eq_edits" };
        if matches!(cfg[slot], Value::Object(_) | Value::Null) {
            cfg[slot][p] = held["g"].clone();
        }
    }
    true
}

fn leave_eq_before() {
    let _lock = lock(&CONFIG_LOCK);
    if let Ok(mut cfg) = get_config()
        && restore_held_eq(&mut cfg)
    {
        let _ = write_config(&cfg);
    }
}

/// The window's Autopilot switch. It goes past `set_config`, which keeps the value on disk.
#[tauri::command]
fn set_auto(on: bool) -> Result<(), String> {
    update_config(|c| c["auto"] = Value::Bool(on))
}

/// Write to a temp file and rename, so the core never reads a half-written file. No fsync, it costs
/// 5 to 15 ms per fader step on the main thread; the core repairs a file a power cut breaks.
fn write_config(cfg: &Value) -> Result<(), String> {
    let path = config_path();
    // own name per process, two writers never share a temp file
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&cfg).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// Hardware outputs and microphones for the pickers, plus the current system defaults, as the core
/// last saw them in the PipeWire registry. Empty until a core has run.
#[tauri::command(async)]
fn list_devices() -> Value {
    core_running()
        .then(|| std::fs::read(runtime_dir().join("mixpilot").join("state.json")).ok())
        .flatten()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|mut s| s.get_mut("devices").map(Value::take))
        .unwrap_or_else(|| serde_json::json!({ "sinks": [], "sources": [], "default_sink": "", "default_source": "", "duplicate": false }))
}

/// Makes a microphone the system default, the same way the GNOME sound settings do.
#[tauri::command(async)]
fn set_default_source(name: String) -> Result<(), String> {
    let value = serde_json::json!({ "name": name }).to_string();
    let ok = output_within(Command::new("pw-metadata").args(["-n", "default", "0", "default.configured.audio.source", &value, "Spa:String:JSON"]), CMD_LIMIT)
        .is_ok_and(|o| o.status.success());
    if ok { Ok(()) } else { Err("Standard-Mikrofon konnte nicht gesetzt werden".into()) }
}

/// Without XDG_RUNTIME_DIR (a cron job, some containers): the session's /run/user/<uid>, else a
/// private directory in /tmp. One that another user created or linked there first is never used.
fn runtime_dir() -> PathBuf {
    use std::os::unix::fs::DirBuilderExt;
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let uid = unsafe { libc::getuid() };
    let run = PathBuf::from(format!("/run/user/{uid}"));
    if private_dir(&run, uid) {
        return run;
    }
    let tmp = std::env::temp_dir().join(format!("mixpilot-{uid}"));
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&tmp);
    if private_dir(&tmp, uid) {
        return tmp;
    }
    let home = std::env::home_dir().unwrap_or_default().join(".cache").join(format!("mixpilot-run-{uid}"));
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&home);
    home
}

/// A real directory (no symlink) of this user that nobody else can enter.
fn private_dir(path: &std::path::Path, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
}

/// Touches a file the core watches, at most once a second; it counts a touch for 3 s.
fn touch(path: PathBuf, last: &std::sync::Mutex<Option<Instant>>) {
    let mut last = lock(last);
    if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
        *last = Some(Instant::now());
        let _ = std::fs::write(path, b"");
    }
}

/// Live data from the core: meters, apps, events. Asked for 20 times a second, so off the main thread; asking
/// makes the core write it at 20 Hz instead of once a second. `mic_test` keeps the microphone open while the microphone page is visible.
#[tauri::command(async)]
fn get_state(mic_test: bool, spectrum: bool) -> Result<Value, String> {
    static VIEWER: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    static MIC: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    static SPECTRUM: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    // a crashed core leaves its last state behind; never show frozen meters
    if !core_running() {
        return Err("core not running".into());
    }
    let dir = runtime_dir().join("mixpilot");
    touch(dir.join("viewer"), &VIEWER);
    if mic_test {
        touch(dir.join("mic-test"), &MIC);
    }
    if spectrum {
        touch(dir.join("spectrum"), &SPECTRUM);
    }
    let text = std::fs::read(dir.join("state.json")).map_err(|e| e.to_string())?;
    serde_json::from_slice(&text).map_err(|e| e.to_string())
}

fn mic_test_file() -> PathBuf {
    runtime_dir().join("mixpilot").join("mic-test.wav")
}

// a window closed and reopened during the five seconds must not start a second recording
static MIC_TEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Five seconds of the processed voice, the same signal Discord and OBS get.
#[tauri::command]
async fn mic_test_record() -> Result<(), String> {
    blocking(record_mic_test).await?
}

fn record_mic_test() -> Result<(), String> {
    // without the core there is no Mixpilot microphone, WirePlumber would hand pw-record the raw one
    if !core_running() {
        return Err("Audio-Kern gestoppt".into());
    }
    if MIC_TEST.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return Err("Der Mikrofon-Test läuft schon".into());
    }
    let file = mic_test_file();
    let result = record_five_seconds(&file);
    // the voice is only kept until it is played back, a failed recording is not played
    if result.is_err() {
        let _ = std::fs::remove_file(&file);
    }
    MIC_TEST.store(false, std::sync::atomic::Ordering::SeqCst);
    result
}

// not via timeout(1): the snap's AppArmor profile refuses to run /usr/bin/timeout
fn record_five_seconds(file: &std::path::Path) -> Result<(), String> {
    let mut cmd = Command::new("pw-record");
    cmd.args(["--target", "mixpilot_mic", "--rate", "48000", "--channels", "1"]).arg(file).stdout(Stdio::null()).stderr(Stdio::null());
    // the kernel sends SIGINT when Mixpilot ends, so a quit during the five seconds stops the recording
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGINT);
            Ok(())
        });
    }
    let mut rec = cmd.spawn().map_err(|e| format!("pw-record: {e}"))?;
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if let Ok(Some(_)) = rec.try_wait() {
            return Err("Aufnahme fehlgeschlagen".into());
        }
    }
    // SIGINT lets pw-record finish the file header; one stuck on a hung PipeWire would block every later test
    unsafe { libc::kill(rec.id() as i32, libc::SIGINT) };
    for _ in 0..20 {
        if !matches!(rec.try_wait(), Ok(None)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = rec.kill();
    let _ = rec.wait();
    if std::fs::metadata(file).is_ok_and(|m| m.len() > 44) { Ok(()) } else { Err("Aufnahme fehlgeschlagen".into()) }
}

#[tauri::command]
async fn mic_test_play() -> Result<(), String> {
    blocking(play_mic_test).await?
}

fn play_mic_test() -> Result<(), String> {
    let file = mic_test_file();
    // on the device Mixpilot plays to, which may differ from the system default
    let mut play = Command::new("pw-play");
    let out = output_sink();
    if out != "@DEFAULT_SINK@" {
        play.args(["--target", &out]);
    }
    let played = play.arg(&file).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let _ = std::fs::remove_file(&file);
    match played {
        Ok(s) if s.success() => Ok(()),
        Ok(_) => Err("Wiedergabe fehlgeschlagen".into()),
        Err(e) => Err(format!("pw-play: {e}")),
    }
}

fn autostart_dir() -> PathBuf {
    env_dir("XDG_CONFIG_HOME", ".config").join("autostart")
}

fn autostart_file() -> PathBuf {
    autostart_dir().join("mixpilot.desktop")
}

#[tauri::command]
fn get_autostart() -> bool {
    autostart_file().is_file()
}

/// Starts Mixpilot at login in the tray, without a window; the app then starts the audio core.
#[tauri::command]
fn set_autostart(on: bool) -> Result<(), String> {
    let file = autostart_file();
    if !on {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    // In the snap, snapd starts the app named in snapcraft.yaml "autostart" from this file in
    // $SNAP_USER_DATA/.config/autostart, so Exec names the snap app instead of a path.
    let exec = if std::env::var_os("SNAP").is_some() {
        "mixpilot --background".to_string()
    } else {
        // an AppImage runs from a mount under /tmp that is gone at the next login; the image itself stays
        let exe = match std::env::var_os("APPIMAGE") {
            Some(p) => PathBuf::from(p),
            None => std::env::current_exe().map_err(|e| e.to_string())?,
        };
        format!("{} --background", exec_path(&exe.canonicalize().unwrap_or(exe).to_string_lossy()))
    };
    std::fs::create_dir_all(autostart_dir()).map_err(|e| e.to_string())?;
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Mixpilot\nComment=Mixer, sound and microphone control\nExec={exec}\nIcon=mixpilot\nX-GNOME-Autostart-enabled=true\n"
    );
    std::fs::write(&file, entry).map_err(|e| e.to_string())
}

/// An entry whose program is gone (a renamed AppImage, a moved build) fails silently at the next
/// login. One that still points at a working program is left alone, whichever build is running.
fn refresh_autostart() {
    let Ok(text) = std::fs::read_to_string(autostart_file()) else { return };
    let target = text.lines().find_map(|l| l.strip_prefix("Exec=")).and_then(|e| e.strip_suffix(" --background")).map(|e| e.trim_matches('"'));
    if std::env::var_os("SNAP").is_none() && target.is_some_and(|t| !std::path::Path::new(t).exists()) {
        let _ = set_autostart(true);
    }
}

/// A path as one quoted Exec argument of a desktop entry. After an update replaced the running
/// binary, Linux names it "<path> (deleted)". Inside quotes the spec reserves " ` $ \ (escaped
/// with a backslash, itself escaped once more for the string value) and % (doubled).
fn exec_path(path: &str) -> String {
    let mut s = String::from("\"");
    for c in path.strip_suffix(" (deleted)").unwrap_or(path).chars() {
        match c {
            '"' | '`' | '$' => s.extend(['\\', '\\', c]),
            '\\' => s.push_str("\\\\\\\\"),
            '%' => s.push_str("%%"),
            _ => s.push(c),
        }
    }
    s.push('"');
    s
}

/// The device Mixpilot plays on: the chosen one, or the system default.
fn output_sink() -> String {
    get_config()
        .ok()
        .and_then(|c| c.get("output").and_then(Value::as_str).map(str::to_string))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "@DEFAULT_SINK@".into())
}

/// PipeWire tools answer in milliseconds; a hung pipewire-pulse keeps pactl waiting for 30 s.
const CMD_LIMIT: Duration = Duration::from_secs(2);

/// Command::output with a time limit. The pipes are read after the exit, so only for short outputs.
fn output_within(cmd: &mut Command, limit: Duration) -> std::io::Result<std::process::Output> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let end = Instant::now() + limit;
    while child.try_wait()?.is_none() {
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, format!("no answer within {} s", limit.as_secs())));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    child.wait_with_output()
}

/// Volume commands run one after another, never in parallel.
static PACTL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn pactl(args: &[&str]) -> Result<String, String> {
    let _serial = lock(&PACTL);
    let out = output_within(Command::new("pactl").args(args).env("LC_ALL", "C"), CMD_LIMIT).map_err(|e| format!("pactl: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[derive(Serialize, Clone)]
struct Master {
    volume: u32,
    mute: bool,
}

/// The last read: device, values, change count at the time of reading, when.
static MASTER: std::sync::Mutex<Option<(String, Master, u64, Instant)>> = std::sync::Mutex::new(None);
/// Sink and server changes `pactl subscribe` reported, and whether it runs at all.
static CHANGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SUBSCRIBED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn master_changed() {
    CHANGES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Device and volume changes from `pactl subscribe`, so the window's poll asks pactl only after one.
/// Restarts with a growing pause when it ends (pipewire-pulse restarted or not there yet).
fn watch_master() {
    std::thread::spawn(|| {
        let mut delay = Duration::from_secs(1);
        loop {
            let started = Instant::now();
            let mut cmd = Command::new("pactl");
            cmd.arg("subscribe").env("LC_ALL", "C").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
            // the kernel ends it with this thread, which lives as long as the app
            unsafe {
                cmd.pre_exec(|| {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                    Ok(())
                });
            }
            if let Ok(mut child) = cmd.spawn() {
                if let Some(out) = child.stdout.take() {
                    master_changed();
                    SUBSCRIBED.store(true, std::sync::atomic::Ordering::SeqCst);
                    for line in std::io::BufRead::lines(std::io::BufReader::new(out)).map_while(Result::ok) {
                        if line.contains(" on sink #") || line.contains(" on server") {
                            master_changed();
                        }
                    }
                }
                SUBSCRIBED.store(false, std::sync::atomic::Ordering::SeqCst);
                let _ = child.wait();
            }
            if started.elapsed() > Duration::from_secs(60) {
                delay = Duration::from_secs(1);
            }
            std::thread::sleep(delay);
            delay = (delay * 2).min(Duration::from_secs(60));
        }
    });
}

/// Master is the volume of the output device itself, the same one GNOME and the volume keys change.
#[tauri::command(async)]
fn get_master() -> Result<Master, String> {
    static WATCH: std::sync::Once = std::sync::Once::new();
    WATCH.call_once(watch_master);
    let sink = output_sink();
    let seen = CHANGES.load(std::sync::atomic::Ordering::SeqCst);
    // read again after 5 s anyway: an event can get lost while subscribe is still connecting
    if SUBSCRIBED.load(std::sync::atomic::Ordering::SeqCst)
        && let Some((s, m, at_change, at)) = &*lock(&MASTER)
        && *s == sink
        && *at_change == seen
        && at.elapsed() < Duration::from_secs(5)
    {
        return Ok(m.clone());
    }
    let vol = pactl(&["get-sink-volume", &sink])?;
    // the loudest channel, like the system's own volume slider
    let top = channel_volumes(&vol).into_iter().max().ok_or("unknown volume format")?;
    let volume = ((top * 100 + NORM / 2) / NORM) as u32;
    let mute = pactl(&["get-sink-mute", &sink])?.contains("yes");
    *lock(&MASTER) = Some((sink, Master { volume, mute }, seen, Instant::now()));
    Ok(Master { volume, mute })
}

/// 100 % in PulseAudio's raw volume units.
const NORM: u64 = 65536;

/// Raw volume of each channel from `pactl get-sink-volume`, for example
/// "Volume: front-left: 65536 / 100% / 0.00 dB,   front-right: 32768 /  50% / -18.06 dB".
fn channel_volumes(out: &str) -> Vec<u64> {
    let parts: Vec<&str> = out.split('/').collect();
    // every channel is "<raw> / <percent> / <dB>", so its raw value ends every second part
    parts.iter().step_by(2).take(parts.len() / 2).filter_map(|p| p.split_whitespace().last()?.parse().ok()).collect()
}

/// Raw volumes that put the loudest channel at `percent` and keep the others' balance to it.
fn scaled(now: &[u64], percent: u32) -> Vec<String> {
    let want = u64::from(percent.min(150)) * NORM / 100;
    match now.iter().copied().max() {
        Some(top) if top > 0 => now.iter().map(|c| (want * c / top).to_string()).collect(),
        _ => vec![want.to_string()],
    }
}

#[tauri::command(async)]
fn set_master(volume: u32) -> Result<(), String> {
    master_changed();
    static BALANCE: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
    let sink = output_sink();
    // a left/right balance set in the system survives the fader; at 0 % every channel is 0, so the
    // last one seen above 0 is kept for the way back up
    let now = pactl(&["get-sink-volume", &sink]).map(|o| channel_volumes(&o)).unwrap_or_default();
    let mut balance = lock(&BALANCE);
    if now.iter().any(|&c| c > 0) {
        balance.clone_from(&now);
    }
    let levels = scaled(if now.iter().all(|&c| c == 0) && balance.len() == now.len() { &balance } else { &now }, volume);
    drop(balance);
    let mut args = vec!["set-sink-volume", sink.as_str()];
    args.extend(levels.iter().map(String::as_str));
    pactl(&args).map(|_| ()).map_err(master_err)
}

fn master_err(e: String) -> String {
    log!("pactl: {e}");
    "Lautstärke des Ausgabegeräts konnte nicht geändert werden".to_string()
}

#[tauri::command(async)]
fn set_master_mute(mute: bool) -> Result<(), String> {
    master_changed();
    pactl(&["set-sink-mute", &output_sink(), if mute { "1" } else { "0" }]).map(|_| ()).map_err(master_err)
}

#[derive(Serialize)]
struct Setup {
    pipewire: bool,
    conflicts: Vec<String>,
    snap: bool,
    snap_missing: Vec<String>,
}

/// Everything the first-run window checks.
#[tauri::command(async)]
fn setup_check() -> Setup {
    let pipewire = output_within(Command::new("pw-cli").args(["info", "0"]), CMD_LIMIT).is_ok_and(|o| o.status.success());
    let running = |name: &str| Command::new("pgrep").arg("-x").arg(name).stdout(Stdio::null()).status().is_ok_and(|s| s.success());
    let conflicts = [("easyeffects", "Easy Effects"), ("jamesdsp", "JamesDSP"), ("jdsp-gui", "JamesDSP")]
        .iter()
        .filter(|(p, _)| running(p))
        .map(|(_, n)| n.to_string())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let snap = std::env::var_os("SNAP").is_some();
    let snap_missing = if snap { snap_missing() } else { Vec::new() };
    Setup { pipewire, conflicts, snap, snap_missing }
}

fn snap_missing() -> Vec<String> {
    ["pipewire", "audio-record"]
        .iter()
        .filter(|plug| !output_within(Command::new("snapctl").args(["is-connected", plug]), CMD_LIMIT).is_ok_and(|o| o.status.success()))
        .map(|p| p.to_string())
        .collect()
}

/// Ko-fi opens in the user's browser, payment never touches Mixpilot.
#[tauri::command]
fn open_support() {
    xdg_open("https://ko-fi.com/simonlinuxcraft");
}

fn xdg_open(url: &str) {
    // waited for on a side thread, otherwise each call leaves a zombie until Mixpilot ends
    if let Ok(mut child) = Command::new("xdg-open").arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

const BUG_EMAIL: &str = "simonlinuxcraft@pm.me";
/// The proxy that forwards reports (the Web3Forms key stays on the server). Every package format
/// sends through it; MIXPILOT_BUG_URL at build time points a fork somewhere else.
const BUG_PROXY: &str = match option_env!("MIXPILOT_BUG_URL") {
    Some(url) => url,
    None => "https://mixpilot-bugreport.mixpilot.workers.dev/submit",
};

fn package() -> &'static str {
    if std::env::var_os("SNAP").is_some() {
        "snap"
    } else if std::env::var_os("FLATPAK_ID").is_some() {
        "flatpak"
    } else if std::env::var_os("APPIMAGE").is_some() {
        "appimage"
    } else {
        "deb/native"
    }
}

#[derive(Serialize)]
struct AppInfo {
    version: &'static str,
    package: &'static str,
    email: &'static str,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo { version: env!("CARGO_PKG_VERSION"), package: package(), email: BUG_EMAIL }
}

/// What a report carries when "Systeminfos anhängen" is on. Nothing personal beyond the device names.
fn system_info() -> String {
    // inside a snap /etc/os-release is the base (Ubuntu Core), the host's lives under hostfs
    let pretty = |p: &str| {
        let t = std::fs::read_to_string(p).ok()?;
        t.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|v| v.trim_matches('"').to_string())
    };
    // strict confinement denies the host's file, /etc/os-release would only name the snap's base
    let os = match (pretty("/var/lib/snapd/hostfs/etc/os-release"), std::env::var_os("SNAP").is_some()) {
        (Some(host), _) => host,
        (None, true) => format!("host hidden by the snap sandbox (base: {})", pretty("/etc/os-release").unwrap_or_else(|| "unknown".into())),
        (None, false) => pretty("/etc/os-release").unwrap_or_else(|| "unknown".into()),
    };
    let kernel = unsafe {
        let mut u: libc::utsname = std::mem::zeroed();
        libc::uname(&mut u);
        let s = |c: &[libc::c_char]| std::ffi::CStr::from_ptr(c.as_ptr()).to_string_lossy().into_owned();
        format!("{} {}", s(&u.release), s(&u.version))
    };
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| "-".into());
    let package = match package() {
        "snap" => match snap_missing() {
            m if m.is_empty() => "snap (plugs connected)".to_string(),
            m => format!("snap (not connected: {})", m.join(", ")),
        },
        p => p.to_string(),
    };
    let server = output_within(Command::new("pactl").arg("info").env("LC_ALL", "C"), CMD_LIMIT)
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).lines().find(|l| l.contains("Server Name")).map(|l| l.trim().to_string()))
        .unwrap_or_else(|| "pactl info: n/a".into());
    let cfg = get_config().unwrap_or(Value::Null);
    let pick = |p: &str| cfg.pointer(p).map(|v| v.to_string()).unwrap_or_else(|| "-".into());
    let devs = list_devices();
    let names = |k: &str| devs[k].as_array().map(|a| a.iter().filter_map(|d| d["name"].as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    // -1 when the core has the microphone closed
    let state = std::fs::read(runtime_dir().join("mixpilot").join("state.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let level = |k: &str| state.as_ref().and_then(|s| s["levels"].get(k)).map(|v| v.to_string()).unwrap_or_else(|| "-".into());
    let (mic_raw, limiter, agc) = (level("mic_raw"), level("limiter_db"), level("mic_agc_db"));
    format!(
        "Mixpilot: {}\nOS: {os}\nKernel: {kernel}\nDesktop: {} | Session: {} | GDK_BACKEND: {}\nPackage: {package}\nAudio: {server}\nCore: {}\nOutput: {} | Input: {}\nDefault sink: {} | Default source: {}\nSinks: {}\nSources: {}\nMic level (raw): {mic_raw} | Auto level: {agc} dB | Limiter: {limiter} dB\nMic: {}\nAutopilot: {} | Auto volume: {}",
        env!("CARGO_PKG_VERSION"),
        env("XDG_CURRENT_DESKTOP"),
        env("XDG_SESSION_TYPE"),
        env("GDK_BACKEND"),
        if core_running() { "running" } else { "not running" },
        pick("/output"),
        pick("/input"),
        devs["default_sink"].as_str().unwrap_or("-"),
        devs["default_source"].as_str().unwrap_or("-"),
        names("sinks"),
        names("sources"),
        pick("/mic"),
        pick("/auto"),
        pick("/auto_volume"),
    )
}

/// The end of the core log, reaching into the previous run when this one has only just started.
fn core_log_tail(lines: usize) -> String {
    let dir = env_dir("XDG_STATE_HOME", ".local/state").join("mixpilot");
    // PipeWire messages in the log are not always valid UTF-8; one bad byte must not empty the report
    let read = |name: &str| std::fs::read(dir.join(name)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let text = read("core.log.1") + &read("core.log");
    let all: Vec<&str> = text.lines().collect();
    let crash = read("crash.log");
    all[all.len().saturating_sub(lines)..].join("\n") + if crash.is_empty() { "" } else { "\nlast crash: " } + &crash
}

fn redact_home(text: &str) -> String {
    let t = ["SNAP_REAL_HOME", "HOME"].iter().filter_map(|k| std::env::var(k).ok()).filter(|h| h.len() > 1).fold(text.to_string(), |t, h| t.replace(h.trim_end_matches('/'), "~"));
    let t = std::env::var("USER").ok().filter(|u| u.len() > 1).map_or(t.clone(), |u| t.replace(&format!("/{u}/"), "/~/"));
    mask_devices(&mask_mac(&t))
}

fn mask_devices(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(p) = ["tunnel.", "raop_sink.", "raop_output."].iter().find(|p| rest.starts_with(**p)) {
            let end = rest.find(|c: char| c.is_whitespace() || c == '"' || c == ',').unwrap_or(rest.len());
            out += p;
            out += "XXXX";
            rest = &rest[end..];
            continue;
        }
        if c == '_' {
            let b = &rest.as_bytes()[1..];
            let n = b.iter().take_while(|x| x.is_ascii_alphanumeric()).count();
            let port = b.get(n..n + 3).is_some_and(|a| a[0] == b'-' && a[1].is_ascii_digit() && a[2].is_ascii_digit());
            if n >= 8 && port && b[..n].iter().any(u8::is_ascii_digit) {
                out += "_XXXX";
                rest = &rest[1 + n..];
                continue;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn mask_mac(text: &str) -> String {
    let b = text.as_bytes();
    let is_mac = |i: usize| {
        b.len() >= i + 17
            && (0..17).all(|k| if k % 3 == 2 { b[i + k] == b[i + 2] && matches!(b[i + k], b'_' | b':' | b'-') } else { b[i + k].is_ascii_hexdigit() })
            && !(i > 0 && b[i - 1].is_ascii_hexdigit())
            && !b.get(i + 17).is_some_and(u8::is_ascii_hexdigit)
    };
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        if is_mac(i) {
            let sep = b[i + 2] as char;
            out += &["XX"; 6].join(&sep.to_string());
            i += 17;
        } else {
            let n = text[i..].chars().next().map_or(1, char::len_utf8);
            out += &text[i..i + n];
            i += n;
        }
    }
    out
}

#[derive(Serialize)]
struct BugInfo {
    can_send: bool,
    email: String,
    info: String,
    log: String,
}

// system_info asks pactl, which must never block the main thread (window and tray)
#[tauri::command]
async fn bug_info() -> Result<BugInfo, String> {
    blocking(|| BugInfo { can_send: true, email: BUG_EMAIL.into(), info: redact_home(&system_info()), log: redact_home(&core_log_tail(60)) }).await
}

#[derive(serde::Deserialize)]
struct BugReport {
    #[serde(default)]
    kind: String,
    description: String,
    errors: String,
    #[serde(default)]
    wish: String,
    email: String,
    include_info: bool,
    include_log: bool,
    // the texts the preview showed, not a fresh read at send time
    info: String,
    log: String,
}

fn report_text(r: &BugReport) -> String {
    let kind = match r.kind.as_str() {
        "idea" => "Type: Idea\n\n",
        "fb" => "Type: Feedback\n\n",
        _ => "",
    };
    let mut t = format!("{kind}{}", r.description.trim());
    if !r.errors.trim().is_empty() {
        t += &format!("\n\n--- Error messages ---\n{}", redact_home(r.errors.trim()));
    }
    if !r.wish.trim().is_empty() {
        t += &format!("\n\n--- Wish ---\n{}", r.wish.trim());
    }
    if r.include_info {
        t += &format!("\n\n--- System ---\n{}", r.info.trim());
    }
    let email = format!("\n\nUser-Email: {}", if r.email.trim().is_empty() { "(not provided)" } else { r.email.trim() });
    if r.include_log {
        let head = "\n\n--- Core log (last 60 lines) ---\n";
        // the proxy keeps 20000 UTF-16 units and would cut the end; the oldest log lines give way instead
        let room = 20_000usize.saturating_sub([t.as_str(), head, &email].iter().map(|s| s.encode_utf16().count()).sum());
        let mut log = r.log.as_str();
        while log.encode_utf16().count() > room {
            log = log.split_once('\n').map_or("", |(_, rest)| rest);
        }
        t += head;
        t += log;
    }
    t + &email
}

/// Sends through the proxy with curl (present on every desktop, staged in the snap).
#[tauri::command]
async fn send_bug_report(report: BugReport) -> Result<(), String> {
    blocking(move || post_bug_report(&report)).await?
}

fn post_bug_report(report: &BugReport) -> Result<(), String> {
    if report.description.trim().len() < 5 && report.wish.trim().len() < 5 {
        return Err("Bitte beschreib kurz, was passiert ist oder was du dir wünschst.".into());
    }
    let mut payload = serde_json::json!({
        "subject": format!("Mixpilot Bug Report v{}", env!("CARGO_PKG_VERSION")),
        "from_name": "Mixpilot App",
        "message": report_text(report),
        "botcheck": "",
    });
    if !report.email.trim().is_empty() {
        payload["email"] = Value::String(report.email.trim().into());
    }
    let mut child = Command::new("curl")
        .args(["-q", "-sS", "-m", "20", "-w", "\n%{http_code}", "-X", "POST", "-H", "Content-Type: application/json", "-H", "Accept: application/json", "--data-binary", "@-", BUG_PROXY])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        // curl may quit before it reads (DNS failure): its own message below says more than "broken pipe"
        let _ = stdin.write_all(payload.to_string().as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or((&text, ""));
    let answer: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if out.status.success() && answer.get("success").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    // an error page from the proxy has no JSON message and curl itself succeeded
    let curl = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(answer.get("message").and_then(Value::as_str).map(str::to_string).filter(|m| !m.is_empty()).unwrap_or(if curl.is_empty() { format!("HTTP {code}") } else { curl }))
}

fn url_encode(t: &str) -> String {
    t.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Encoded text cut at `limit` bytes, never inside a character: mail programs cut very long mailto links.
fn url_encode_capped(t: &str, limit: usize) -> String {
    let mut out = String::new();
    for c in t.chars() {
        let e = url_encode(c.encode_utf8(&mut [0; 4]));
        if out.len() + e.len() > limit {
            break;
        }
        out += &e;
    }
    out
}

/// Fallback without a configured endpoint: the user's mail program with the report filled in.
#[tauri::command(async)]
fn mail_bug_report(report: BugReport) {
    // the log is left out here, it would not fit
    let body = url_encode_capped(&report_text(&BugReport { include_log: false, ..report }), 8000);
    let url = format!("mailto:{BUG_EMAIL}?subject={}&body={body}", url_encode(&format!("Mixpilot Bug Report v{}", env!("CARGO_PKG_VERSION"))));
    xdg_open(&url);
}

#[tauri::command]
async fn open_bug_report(app: AppHandle, errors: Option<String>) -> Result<(), String> {
    let errors = Value::String(errors.unwrap_or_default());
    if let Some(w) = app.get_webview_window("bugreport") {
        // still loading: the function is not there yet
        let _ = w.eval(format!("window.prefillErrors?.({errors})"));
        bring_to_front(&w);
        return Ok(());
    }
    WebviewWindowBuilder::new(&app, "bugreport", WebviewUrl::App("bugreport.html".into()))
        .title(tr("Fehler und Feedback", "Bugs and feedback"))
        .initialization_script(format!("{}window.BUG_ERRORS = {errors};", lang_script()))
        .inner_size(580.0, 680.0)
        .min_inner_size(480.0, 600.0)
        .zoom_hotkeys_enabled(true)
        .decorations(false)
        .transparent(true)
        // shown only once the page is loaded: showing it earlier blocks the whole app up to 500 ms
        .visible(false)
        .on_page_load(|w, p| {
            if p.event() == tauri::webview::PageLoadEvent::Finished {
                let _ = w.show();
            }
        })
        .build()
        .map(|w| hide_menubar(&w))
        .map_err(|e| e.to_string())
}

/// Under native Wayland a client cannot raise or un-minimize itself; hiding and showing maps the
/// window again, which the compositor brings up. Same calls are harmless on X11.
fn bring_to_front(w: &tauri::WebviewWindow) {
    let _ = w.hide();
    let _ = w.show();
    let _ = w.set_focus();
}

/// Opens the window, or brings the existing one to the front. The window is created on demand and
/// destroyed on close, so the background app (tray + core) does not keep a web view in memory.
fn show_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        bring_to_front(&w);
        return;
    }
    if let Some(cfg) = app.config().app.windows.first() {
        match WebviewWindowBuilder::from_config(app, cfg).and_then(|b| b.initialization_script(lang_script()).build()) {
            Ok(w) => hide_menubar(&w),
            Err(e) => log!("window: {e}"),
        }
    }
}

// GtkApplicationWindow keeps an empty 1 px menu bar over the page, which shows as a line once the window is transparent
fn hide_menubar(w: &tauri::WebviewWindow) {
    use gtk::prelude::ApplicationWindowExt;
    let w2 = w.clone();
    let _ = w.run_on_main_thread(move || {
        if let Ok(g) = w2.gtk_window() {
            g.set_show_menubar(false);
        }
    });
}

fn ipc_socket() -> PathBuf {
    runtime_dir().join("mixpilot").join("app.sock")
}

/// A second start (menu entry while the tray app runs) only asks the running one to show its window.
fn hand_over(msg: &str) -> bool {
    let Ok(mut s) = UnixStream::connect(ipc_socket()) else { return false };
    let _ = s.write_all(msg.as_bytes());
    true
}

/// Switches for a key bound in the desktop's own settings, where the shortcut portal is missing
/// (X11, Sway, COSMIC, GNOME before 48), and for scripts.
const COMMANDS: [&str; 7] = ["--toggle-mute", "--mute", "--unmute", "--toggle-autopilot", "--chatmix-game", "--chatmix-chat", "--quit"];

fn run_command(cmd: &str) {
    let done = match cmd {
        "--toggle-mute" => key_mute(|on| !on),
        "--mute" => key_mute(|_| true),
        "--unmute" => key_mute(|_| false),
        "--toggle-autopilot" => update_config(|c| c["auto"] = Value::Bool(!c["auto"].as_bool().unwrap_or(true))),
        "--chatmix-game" => step_chatmix(-10.0),
        "--chatmix-chat" => step_chatmix(10.0),
        _ => Ok(()),
    };
    if let Err(e) = done {
        log!("{cmd}: {e}");
    }
}

/// Held for the whole run by the one tray app of the session. None: another start holds it.
fn app_lock(path: &std::path::Path) -> std::io::Result<Option<std::fs::File>> {
    std::fs::create_dir_all(path.parent().unwrap_or(path))?;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    Ok((unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(f))
}

fn listen(app: AppHandle) {
    let path = ipc_socket();
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            log!("socket {}: {e}", path.display());
            return;
        }
    };
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut msg = String::new();
            // a client that never closes must not block every later start
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let _ = Read::take(&mut stream, 64).read_to_string(&mut msg);
            let a = app.clone();
            match msg.as_str() {
                "show" => {
                    let _ = app.run_on_main_thread(move || show_window(&a));
                }
                "--quit" => {
                    std::thread::spawn(move || quit_app(a));
                }
                cmd => run_command(cmd),
            }
        }
    });
}

/// Stops the audio core: all apps fall back to their normal device.
/// SIGKILL after 2 s: a core hung in its main loop would otherwise keep its nodes and swallow the audio.
fn stop_core() {
    let Some(pid) = core_pid() else { return };
    for sig in [libc::SIGTERM, libc::SIGKILL] {
        unsafe { libc::kill(pid, sig) };
        for _ in 0..40 {
            if !core_running() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

/// German for German locales, English for everyone else. The UI gets the same choice.
fn german() -> bool {
    // the language picked in the settings wins over the system's
    german_in(&get_config().unwrap_or(Value::Null))
}

fn german_in(cfg: &Value) -> bool {
    match cfg["lang"].as_str() {
        Some("de") => true,
        Some("en") => false,
        _ => system_german(),
    }
}

fn system_german() -> bool {
    ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.is_empty()).is_some_and(|v| v.starts_with("de"))
}

fn tr(de: &'static str, en: &'static str) -> &'static str {
    if german() { de } else { en }
}

/// The system's language goes along for "Sprache: System" in the settings.
fn lang_script() -> String {
    format!("window.MIXPILOT_LANG = '{}'; window.MIXPILOT_SYS_LANG = '{}';", tr("de", "en"), if system_german() { "de" } else { "en" })
}

/// GNOME without the AppIndicator extension (Fedora, Arch, Debian) has no tray host.
fn tray_available() -> bool {
    let Ok(c) = dbus::blocking::Connection::new_session() else { return true };
    let bus = c.with_proxy("org.freedesktop.DBus", "/org/freedesktop/DBus", std::time::Duration::from_millis(500));
    bus.method_call("org.freedesktop.DBus", "NameHasOwner", ("org.kde.StatusNotifierWatcher",)).map(|(b,): (bool,)| b).unwrap_or(true)
}

/// Ends Mixpilot completely: the core stops and apps play on their normal device again. Off the
/// main thread: stopping the core can take seconds, the window and the tray must not freeze meanwhile.
#[tauri::command(async)]
fn quit_app(app: AppHandle) {
    {
        let _start = lock(&STARTING);
        QUITTING.store(true, std::sync::atomic::Ordering::Relaxed);
        stop_core();
    }
    let _ = std::fs::remove_file(ipc_socket());
    app.exit(0);
}

fn set_mic_mute(f: impl FnOnce(bool) -> bool) -> Result<(), String> {
    update_config(|c| {
        if !c["mic"].is_object() {
            c["mic"] = serde_json::json!({});
        }
        let now = c["mic"]["mute"].as_bool().unwrap_or(false);
        c["mic"]["mute"] = Value::Bool(f(now));
    })
    .inspect_err(|e| log!("microphone mute: {e}"))
}

/// Mute from the push-to-mute key or a command. In a full-screen game or without a tray nothing
/// else shows which way it went, so the desktop says it for two seconds.
fn key_mute(f: impl FnOnce(bool) -> bool) -> Result<(), String> {
    let mut muted = false;
    set_mic_mute(|on| {
        muted = f(on);
        muted
    })?;
    notify_mute(muted);
    Ok(())
}

fn notify_mute(muted: bool) {
    use dbus::arg::{PropMap, Variant};
    // the next one replaces the last instead of stacking up
    static LAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let Ok(c) = dbus::blocking::Connection::new_session() else { return };
    let service = c.with_proxy("org.freedesktop.Notifications", "/org/freedesktop/Notifications", Duration::from_secs(1));
    let (icon, text) = if muted {
        ("microphone-sensitivity-muted-symbolic", tr("Mikrofon stumm", "Microphone muted"))
    } else {
        ("audio-input-microphone-symbolic", tr("Mikrofon an", "Microphone on"))
    };
    let mut hints = PropMap::new();
    hints.insert("transient".into(), Variant(Box::new(true)));
    hints.insert("desktop-entry".into(), Variant(Box::new("mixpilot".to_string())));
    let last = LAST.load(std::sync::atomic::Ordering::Relaxed);
    let sent: Result<(u32,), _> = service.method_call("org.freedesktop.Notifications", "Notify", ("Mixpilot", last, icon, text, "", Vec::<&str>::new(), hints, 2000i32));
    if let Ok((id,)) = sent {
        LAST.store(id, std::sync::atomic::Ordering::Relaxed);
    }
}

/// ChatMix from a key or a command, in steps of 10. Negative is more Game.
// An open window takes the new value over within a second (pollConfig); a save from it
// in that second wins. Route ChatMix through its own command like `set_auto` if that ever bites.
fn step_chatmix(by: f64) -> Result<(), String> {
    update_config(|c| c["chatmix"] = serde_json::json!((c["chatmix"].as_f64().unwrap_or(0.0) + by).clamp(-100.0, 100.0)))
}

fn on_hotkey(id: &str) {
    let _ = match id {
        "chatmix-game" => step_chatmix(-10.0),
        "chatmix-chat" => step_chatmix(10.0),
        _ => key_mute(|on| !on),
    };
}

/// The desktop's own file dialog, through the portal inside a sandbox. Waits for the user.
fn pick_file(app: &AppHandle, save: bool) -> Option<PathBuf> {
    use gtk::prelude::*;
    let (tx, rx) = std::sync::mpsc::channel();
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        let parent = a.get_webview_window("main").and_then(|w| w.gtk_window().ok());
        let title = if save { tr("Einstellungen exportieren", "Export settings") } else { tr("Einstellungen importieren", "Import settings") };
        let action = if save { gtk::FileChooserAction::Save } else { gtk::FileChooserAction::Open };
        let d = gtk::FileChooserNative::new(Some(title), parent.as_ref(), action, None, None);
        let json = gtk::FileFilter::new();
        json.set_name(Some(tr("Mixpilot-Einstellungen (*.json)", "Mixpilot settings (*.json)")));
        json.add_pattern("*.json");
        json.add_pattern("*.JSON");
        d.add_filter(json);
        let all = gtk::FileFilter::new();
        all.set_name(Some(tr("Alle Dateien", "All files")));
        all.add_pattern("*");
        d.add_filter(all);
        if save {
            d.set_current_name("mixpilot.json");
            d.set_do_overwrite_confirmation(true);
        }
        let picked = (d.run() == gtk::ResponseType::Accept).then(|| d.filename()).flatten();
        let _ = tx.send(picked);
    });
    rx.recv().ok().flatten()
}

/// Replaces the whole settings file, for import and reset.
fn replace_config(cfg: &Value) -> Result<(), String> {
    let _lock = lock(&CONFIG_LOCK);
    write_config(cfg)?;
    if let Some(sync) = TRAY_SYNC.get() {
        sync(cfg);
    }
    Ok(())
}

/// false: the user closed the dialog.
#[tauri::command(async)]
fn export_config(app: AppHandle) -> Result<bool, String> {
    let Some(mut to) = pick_file(&app, true) else { return Ok(false) };
    if to.extension().is_none() {
        to.set_extension("json");
    }
    // read first: copying onto the settings file itself would empty it
    let text = std::fs::read(config_path()).map_err(|e| e.to_string())?;
    std::fs::write(to, text).map(|_| true).map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn import_config(app: AppHandle) -> Result<bool, String> {
    let Some(from) = pick_file(&app, false) else { return Ok(false) };
    // a settings file is a few kB; anything big is the wrong file
    if std::fs::metadata(&from).map_err(|e| e.to_string())?.len() > 1 << 20 {
        return Err(tr("Das ist keine Mixpilot-Einstellungsdatei.", "This is not a Mixpilot settings file.").into());
    }
    let mut cfg: Value = std::fs::read_to_string(from).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    // every Mixpilot file has the channels; the core fills in whatever else is missing
    if !cfg.is_object() || !cfg["game"].is_object() {
        return Err(tr("Das ist keine Mixpilot-Einstellungsdatei.", "This is not a Mixpilot settings file.").into());
    }
    if let Some(o) = cfg.as_object_mut() {
        o.remove("config_reset");
        o.insert("mic_hotkey".into(), hotkey::on().into());
    }
    replace_config(&cfg).map(|_| true)
}

/// Back to the state of a first start. The defaults come from the core, the only place that has them.
#[tauri::command(async)]
fn reset_config() -> Result<(), String> {
    let core = core_binary().ok_or("mixpilot-core not found")?;
    // with a limit: a core from before this option would start up instead of answering
    let out = output_within(Command::new(core).arg("--default-config"), CMD_LIMIT).map_err(|e| e.to_string())?;
    let cfg: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    if !cfg.is_object() {
        return Err("no defaults from the core".into());
    }
    if hotkey::on() {
        hotkey::send(hotkey::Cmd::Off)?;
    }
    replace_config(&cfg)
}

/// The window's way out of a mute when there is neither a tray nor a push-to-mute key.
#[tauri::command]
fn unmute_mic() -> Result<(), String> {
    set_mic_mute(|_| false)
}

#[tauri::command]
fn hotkey_status() -> hotkey::Status {
    hotkey::status()
}

#[tauri::command]
async fn set_hotkey(on: bool) -> Result<hotkey::Status, String> {
    blocking(move || hotkey::send(if on { hotkey::Cmd::On } else { hotkey::Cmd::Off })).await?
}

#[tauri::command]
async fn change_hotkey() -> Result<hotkey::Status, String> {
    blocking(|| hotkey::send(hotkey::Cmd::Change)).await?
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let cfg = get_config().unwrap_or(Value::Null);
    let flag = |ptr: &str, default: bool| cfg.pointer(ptr).and_then(Value::as_bool).unwrap_or(default);
    let open = MenuItem::with_id(app, "open", tr("Mixpilot öffnen", "Open Mixpilot"), true, None::<&str>)?;
    let bug = MenuItem::with_id(app, "bug", tr("Fehler melden", "Report a bug"), true, None::<&str>)?;
    let auto = CheckMenuItem::with_id(app, "auto", "Autopilot", true, flag("/auto", true), None::<&str>)?;
    let mute = CheckMenuItem::with_id(app, "mute", tr("Mikrofon stumm", "Mute microphone"), true, flag("/mic/mute", false), None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", tr("Beenden", "Quit"), true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[&open, &PredefinedMenuItem::separator(app)?, &auto, &mute, &PredefinedMenuItem::separator(app)?, &bug, &quit],
    )?;
    let (auto2, mute2) = (auto.clone(), mute.clone());
    let texts = [(open.clone(), "Mixpilot öffnen", "Open Mixpilot"), (bug.clone(), "Fehler melden", "Report a bug"), (quit.clone(), "Beenden", "Quit")];
    // simplified logo: the full app icon blurs at 22 px
    let tray_icon = tauri::include_image!("icons/tray.png");
    let tray = TrayIconBuilder::with_id("mixpilot").tooltip("Mixpilot").icon(tray_icon.clone()).menu(&menu).show_menu_on_left_click(true);
    let tray = tray.on_menu_event(move |app, event| match event.id().as_ref() {
        "open" => show_window(app),
        "bug" => {
            let a = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = open_bug_report(a, None).await;
            });
        }
        // GTK already flipped the check mark; if the settings cannot be written, flip it back
        "auto" => {
            let on = auto2.is_checked().unwrap_or(true);
            if let Err(e) = set_auto(on) {
                log!("tray: {e}");
                let _ = auto2.set_checked(!on);
            }
        }
        "mute" => {
            let on = mute2.is_checked().unwrap_or(false);
            if set_mic_mute(|_| on).is_err() {
                let _ = mute2.set_checked(!on);
            }
        }
        "quit" => {
            let a = app.clone();
            std::thread::spawn(move || quit_app(a));
        }
        _ => {}
    })
    .build(app)?;

    // keep the check marks and the muted icon in step with changes made in the window
    let normal = Some(tray_icon);
    let muted_icon = tauri::include_image!("icons/tray-muted.png");
    let shown = std::sync::Mutex::new((true, false));
    let shown_german = std::sync::Mutex::new(german_in(&cfg));
    let apply = std::sync::Arc::new(move |c: &Value| {
        let now = (c.pointer("/auto").and_then(Value::as_bool).unwrap_or(true), c.pointer("/mic/mute").and_then(Value::as_bool).unwrap_or(false));
        let mut shown = lock(&shown);
        if now != *shown {
            let _ = auto.set_checked(now.0);
            let _ = mute.set_checked(now.1);
            if now.1 != shown.1 {
                let _ = tray.set_icon(if now.1 { Some(muted_icon.clone()) } else { normal.clone() });
            }
            *shown = now;
        }
        let de = german_in(c);
        let mut was = lock(&shown_german);
        if de != *was {
            for (item, german, english) in &texts {
                let _ = item.set_text(if de { *german } else { *english });
            }
            let _ = mute.set_text(if de { "Mikrofon stumm" } else { "Mute microphone" });
            *was = de;
        }
    });
    apply(&cfg);
    let handle = app.clone();
    let (sent, done) = (std::sync::atomic::AtomicU64::new(0), std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)));
    let _ = TRAY_SYNC.set(Box::new(move |c: &Value| {
        let n = sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let (apply, done, c) = (apply.clone(), done.clone(), c.clone());
        let _ = handle.run_on_main_thread(move || {
            if done.fetch_max(n, std::sync::atomic::Ordering::SeqCst) < n {
                apply(&c);
            }
        });
    }));
    Ok(())
}

fn main() {
    let background = std::env::args().any(|a| a == "--background");
    if let Some(cmd) = std::env::args().skip(1).find(|a| COMMANDS.contains(&a.as_str())) {
        // the running app does it under its own lock; without one the settings file is all there is
        if !hand_over(&cmd) {
            if cmd == "--quit" { stop_core() } else { run_command(&cmd) }
        }
        return;
    }
    // The socket answers only once the window exists. A start before that (autostart plus a click at
    // login) waits for it instead of becoming a second tray app with its own core watchdog.
    let mut waited = 0;
    let _lock = loop {
        if hand_over(if background { "" } else { "show" }) {
            return;
        }
        match app_lock(&runtime_dir().join("mixpilot").join("app.lock")) {
            Ok(Some(f)) => break Some(f),
            Ok(None) if waited < 100 => {
                waited += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(None) => {
                log!("already running but not answering");
                return;
            }
            Err(e) => {
                log!("app lock: {e}");
                break None;
            }
        }
    };
    leave_eq_before();
    if let Err(e) = start_core() {
        log!("{e}");
    }
    watch_core();
    let app = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            core_status,
            ensure_core,
            get_config,
            set_config,
            set_auto,
            list_devices,
            set_default_source,
            get_state,
            get_autostart,
            set_autostart,
            get_master,
            set_master,
            set_master_mute,
            open_support,
            open_bug_report,
            bug_info,
            send_bug_report,
            mail_bug_report,
            setup_check,
            app_info,
            hotkey_status,
            unmute_mic,
            mic_test_record,
            mic_test_play,
            set_hotkey,
            change_hotkey,
            export_config,
            import_config,
            reset_config,
            quit_app
        ])
        .on_window_event(|w, e| {
            if w.label() == "main" && matches!(e, tauri::WindowEvent::Destroyed) {
                leave_eq_before();
            }
            // without a tray icon or a host showing it there is no way back to a hidden window: minimize instead
            let tauri::WindowEvent::CloseRequested { api, .. } = e else { return };
            if w.label() != "main" {
                return;
            }
            // "Beim Schließen: Beenden" in the settings
            if get_config().is_ok_and(|c| c["close_quits"] == true) {
                api.prevent_close();
                let app = w.app_handle().clone();
                std::thread::spawn(move || quit_app(app));
            } else if !(TRAY_BUILT.load(std::sync::atomic::Ordering::Relaxed) && tray_available()) {
                api.prevent_close();
                let _ = w.minimize();
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            // a quit during a microphone test lets pw-record finish the file, nothing else would remove it
            let _ = std::fs::remove_file(mic_test_file());
            // without the AppIndicator library installed the tray crate panics instead of returning an error
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build_tray(&handle))) {
                Ok(Ok(())) => TRAY_BUILT.store(true, std::sync::atomic::Ordering::Relaxed),
                // no tray (desktop without AppIndicator support): the window stays the way back in
                Ok(Err(e)) => log!("tray: {e}"),
                Err(_) => log!("tray: no AppIndicator library"),
            }
            refresh_autostart();
            listen(handle.clone());
            let restore = get_config().ok().and_then(|c| c["mic_hotkey"].as_bool()).unwrap_or(false);
            hotkey::start(restore, on_hotkey);
            if !background {
                show_window(&handle);
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| {
            log!("{e}");
            std::process::exit(1);
        });
    app.run(|_, event| {
        // closing the window keeps Mixpilot in the tray; only "Beenden" (exit with a code) ends it
        if let RunEvent::ExitRequested { code: None, api, .. } = event {
            api.prevent_exit();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_exec_survives_odd_paths() {
        assert_eq!(exec_path("/usr/bin/mixpilot (deleted)"), r#""/usr/bin/mixpilot""#);
        assert_eq!(exec_path("/home/a b/Mixpilot.AppImage"), r#""/home/a b/Mixpilot.AppImage""#);
        assert_eq!(exec_path(r#"/x/100%/"q"/$v/`c`/\b"#), r#""/x/100%%/\\"q\\"/\\$v/\\`c\\`/\\\\b""#);
    }

    #[test]
    fn master_keeps_the_balance() {
        let stereo = "Volume: front-left: 65536 / 100% / 0.00 dB,   front-right: 32768 /  50% / -18.06 dB\n        balance -0.50\n";
        assert_eq!(super::channel_volumes(stereo), [65536, 32768]);
        assert_eq!(super::channel_volumes("Volume: mono: 19661 /  30% / -31.37 dB\n"), [19661]);
        // the loudest channel goes to 30 %, the other keeps half of it
        assert_eq!(super::scaled(&[65536, 32768], 30), ["19660", "9830"]);
        assert_eq!(super::scaled(&[0, 0], 30), ["19660"]);
        assert_eq!(super::scaled(&[], 200), ["98304"]);
    }

    #[test]
    fn config_path_respects_xdg() {
        // SAFETY: single-threaded test
        unsafe { std::env::set_var("XDG_CONFIG_HOME", "/x") };
        assert_eq!(config_path(), std::path::Path::new("/x/mixpilot/config.json"));
    }

    #[test]
    fn one_app_holds_the_lock() {
        let path = std::env::temp_dir().join(format!("mixpilot-app-lock-test-{}", std::process::id())).join("app.lock");
        let first = app_lock(&path).unwrap();
        assert!(first.is_some());
        assert!(app_lock(&path).unwrap().is_none());
        drop(first);
        // a child another test spawns right now holds a copy of the descriptor until it execs
        assert!((0..100).any(|_| app_lock(&path).unwrap().is_some() || { std::thread::sleep(Duration::from_millis(10)); false }));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn dev_core_only_from_the_source_tree() {
        assert!(dev_core(std::path::Path::new("/home/u/mixpilot/app/target/release")).is_some());
        assert!(dev_core(std::path::Path::new("/tmp/.mount_MixpiXy/usr/bin")).is_none());
        assert!(dev_core(std::path::Path::new("/usr/bin")).is_none());
    }

    #[test]
    fn mail_body_stays_short_and_whole() {
        let b = url_encode_capped(&"ü\n".repeat(5000), 8000);
        assert!(b.len() <= 8000 && b.len() > 7990 && !b.ends_with("%C3"));
        assert_eq!(url_encode_capped("a b", 100), "a%20b");
    }

    #[test]
    fn report_sends_what_the_preview_showed() {
        let r = BugReport {
            kind: String::new(),
            description: "it broke".into(),
            errors: String::new(),
            wish: "more presets".into(),
            email: String::new(),
            include_info: true,
            include_log: false,
            info: "OS: as shown".into(),
            log: "core: as shown".into(),
        };
        let t = report_text(&r);
        assert!(t.contains("OS: as shown") && !t.contains("core: as shown") && t.contains("--- Wish ---\nmore presets"));
        let long = BugReport { include_log: true, email: "a@b.de".into(), log: (0..400).map(|i| format!("line {i} {}\n", "x".repeat(80))).collect(), ..r };
        let t = report_text(&long);
        assert!(t.encode_utf16().count() <= 20_000 && t.contains("line 399") && !t.contains("line 0 ") && t.ends_with("User-Email: a@b.de"));
    }

    #[test]
    fn reports_hide_the_home_folder() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(redact_home(&format!("config {home}/.config/mixpilot/config.json")), "config ~/.config/mixpilot/config.json");
        assert_eq!(redact_home("no path here"), "no path here");
        assert_eq!(mask_mac("bluez_output.AA_BB_CC_dd_ee_0F.1, 00:11:22:33:44:55 ü"), "bluez_output.XX_XX_XX_XX_XX_XX.1, XX:XX:XX:XX:XX:XX ü");
        assert_eq!(mask_mac("usb-0d8c_0014-00 12:34:56 AA_BB-CC_DD_EE_FF"), "usb-0d8c_0014-00 12:34:56 AA_BB-CC_DD_EE_FF");
        assert_eq!(
            mask_devices("alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y8ABC1234567-00.analog-stereo, raop_sink.kueche.local.192.168.1.20.7000, \"tunnel.pc.local.alsa_out\" ü"),
            "alsa_output.usb-Focusrite_Scarlett_2i2_USB_XXXX-00.analog-stereo, raop_sink.XXXX, \"tunnel.XXXX\" ü"
        );
        let plain = "alsa_output.usb-Logitech_A50_X-00.analog-stereo, alsa_input.usb-C-Media_Electronics_Inc._USB_Audio_Device-00.mono, alsa_output.pci-0000_0a_00.4.analog-stereo, usb-0d8c_0014-00";
        assert_eq!(mask_devices(plain), plain);
    }

    #[test]
    fn commands_end_within_the_limit() {
        let t = Instant::now();
        let e = output_within(Command::new("sleep").arg("5"), Duration::from_millis(200)).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(1));
        let out = output_within(Command::new("echo").arg("hi"), CMD_LIMIT).unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "hi\n");
    }

    #[test]
    fn log_rotates_under_a_running_writer() {
        let dir = std::env::temp_dir().join(format!("mixpilot-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut core = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("core.log")).unwrap();
        core.write_all(&vec![b'a'; 300 * 1024]).unwrap();
        rotate_log(&dir);
        core.write_all(b"after\n").unwrap();
        assert_eq!(std::fs::metadata(dir.join("core.log.1")).unwrap().len(), 300 * 1024);
        assert_eq!(std::fs::read(dir.join("core.log")).unwrap(), b"after\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn log_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mixpilot-logmode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("core.log"), b"old\n").unwrap();
        std::fs::set_permissions(dir.join("core.log"), std::fs::Permissions::from_mode(0o664)).unwrap();
        open_log(&dir).unwrap();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("core.log")), 0o600);
        assert_eq!(std::fs::read(dir.join("core.log")).unwrap(), b"old\n");
        std::fs::remove_file(dir.join("core.log")).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn mute_and_reset_note_come_from_disk() {
        let disk = serde_json::json!({ "auto": false, "mic": { "mute": true }, "config_reset": "/c/config.json.broken-1" });
        // Autopilot switched off in the tray while the window still holds it on
        let mut cfg = serde_json::json!({ "auto": true, "mic": { "mute": false } });
        keep_from_disk(&mut cfg, Some(&disk));
        assert_eq!(cfg, disk);
        // shown: the window sends null and the note goes
        let mut cfg = serde_json::json!({ "auto": false, "mic": { "mute": true }, "config_reset": null });
        keep_from_disk(&mut cfg, Some(&disk));
        assert_eq!(cfg, serde_json::json!({ "auto": false, "mic": { "mute": true } }));
        // unreadable file on disk: the window's copy is written as it is
        let mut cfg = serde_json::json!({ "mic": { "mute": false } });
        keep_from_disk(&mut cfg, None);
        assert_eq!(cfg, serde_json::json!({ "mic": { "mute": false } }));
    }

    #[test]
    fn held_eq_curve_comes_back() {
        let own = serde_json::json!([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        let mut cfg = serde_json::json!({ "eq_presets": { "Mine": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0] }, "eq_held": { "p": "Mine", "g": own } });
        assert!(restore_held_eq(&mut cfg));
        assert_eq!(cfg, serde_json::json!({ "eq_presets": { "Mine": own } }));
        let mut cfg = serde_json::json!({ "eq_presets": {}, "eq_held": { "p": "bass", "g": own } });
        assert!(restore_held_eq(&mut cfg));
        assert_eq!(cfg, serde_json::json!({ "eq_presets": {}, "eq_edits": { "bass": own } }));
        for (broken, left) in [
            (serde_json::json!({ "eq_held": { "p": "bass", "g": [1, 2] } }), serde_json::json!({})),
            (serde_json::json!({ "eq_held": { "p": "bass", "g": ["a", 0, 0, 0, 0, 0, 0, 0, 0, 0] } }), serde_json::json!({})),
            (serde_json::json!({ "eq_held": 5 }), serde_json::json!({})),
            (serde_json::json!({ "eq_edits": [], "eq_held": { "p": "bass", "g": own } }), serde_json::json!({ "eq_edits": [] })),
        ] {
            let mut cfg = broken;
            assert!(restore_held_eq(&mut cfg));
            assert_eq!(cfg, left);
        }
        let mut cfg = serde_json::json!({ "eq_edits": { "bass": own } });
        assert!(!restore_held_eq(&mut cfg));
        assert_eq!(cfg, serde_json::json!({ "eq_edits": { "bass": own } }));
    }
}
