//! Best-effort labels derived from sky0458/mstsc-mgr's src/session_titles.rs
//! (08bf12922627dc66fe2bd73a024e707be7a9b9ce, MIT; docs/MSTSC-MIT.txt).
//! This module never serves as discovery or authentication for other sessions.
use std::{
    ffi::c_void, os::windows::io::AsRawHandle, process::Child, ptr,
    time::{Duration, Instant},
};
use tempfile::TempPath;
use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{
        CloseThreadpoolWait, CreateThreadpoolWait, SetThreadpoolWait, WaitForSingleObject,
        PTP_CALLBACK_INSTANCE, PTP_WAIT,
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GetAncestor, GetClassNameW, GetPropW, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible, RemovePropW, SendMessageTimeoutW,
        SetPropW, GA_ROOT, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT, WM_SETTEXT,
    },
};

const CLASS: &str = "TscShellContainerClass";
const DISCOVER_EVERY: Duration = Duration::from_millis(500);
const DISCOVER_FOR: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(1);
const MAX_LABEL_UTF16: usize = 512;
const WRITE_TIMEOUT_MS: u32 = 100;
const MARK: HANDLE = 1usize as HANDLE; // opaque non-null value; never dereferenced

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Container {
    raw: isize,
    thread: u32,
}
impl Container {
    fn hwnd(self) -> HWND { self.raw as HWND }

    fn inspect(hwnd: HWND, child_pid: u32) -> Option<Self> {
        let mut pid = 0;
        // SAFETY: system queries of a top-level HWND only; no app memory is accessed.
        unsafe {
            let thread = GetWindowThreadProcessId(hwnd, &mut pid);
            if thread == 0 || pid != child_pid || GetAncestor(hwnd, GA_ROOT) != hwnd {
                return None;
            }
            let mut class = [0u16; 64];
            let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
            if n <= 0 || !CLASS.encode_utf16().eq(class[..n as usize].iter().copied()) {
                return None;
            }
            Some(Self { raw: hwnd as isize, thread })
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Candidate {
    None,
    One(Container),
    Uncertain,
}
struct Search { pid: u32, found: Candidate }
fn one_container(child_pid: u32) -> Candidate {
    let mut search = Search { pid: child_pid, found: Candidate::None };
    // SAFETY: EnumWindows calls synchronously; the callback neither stores
    // the stack pointer nor changes any window.
    let complete = unsafe { EnumWindows(Some(visit), (&mut search as *mut Search) as isize) };
    if complete == 0 { Candidate::Uncertain } else { search.found }
}
unsafe extern "system" fn visit(hwnd: HWND, context: isize) -> i32 {
    // SAFETY: valid only for the synchronous enumeration above.
    let search = unsafe { &mut *(context as *mut Search) };
    if let Some(window) = Container::inspect(hwnd, search.pid) {
        if search.found != Candidate::None {
            // Two containers (including a temporarily hidden one) cannot be
            // disambiguated without guessing which session is ours.
            search.found = Candidate::Uncertain;
            return 0;
        }
        search.found = Candidate::One(window);
    }
    1
}

struct Lease {
    pid: u32,
    window: Container,
    key: Vec<u16>,
}
#[derive(Debug, PartialEq, Eq)]
enum LabelStep { Keep, Retry, Stop }
impl Lease {
    fn attach(pid: u32, window: Container, alive: impl Fn() -> bool) -> Option<Self> {
        if !alive() || Container::inspect(window.hwnd(), pid) != Some(window) {
            return None;
        }
        let name = format!("io.github.sky0458.pa-work-tools.SessionLabel.{}", uuid::Uuid::new_v4());
        let key = name.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        // One private User32 property is tied to this HWND's lifetime and
        // disappears with it. An HWND number or thread ID alone can be reused.
        // UIPI refusal is an unlabelled session, not a reason to elevate.
        if one_container(pid) != Candidate::One(window) || !alive()
            || Container::inspect(window.hwnd(), pid) != Some(window)
            || unsafe { SetPropW(window.hwnd(), key.as_ptr(), MARK) } == 0 {
            return None;
        }
        let lease = Self { pid, window, key };
        (alive() && lease.matches()).then_some(lease)
    }

    fn matches(&self) -> bool {
        Container::inspect(self.window.hwnd(), self.pid) == Some(self.window)
            && unsafe { GetPropW(self.window.hwnd(), self.key.as_ptr()) } == MARK
    }

    fn apply(&self, desired: &[u16], current: &mut [u16], alive: impl Fn() -> bool) -> LabelStep {
        if !alive() || !self.matches() { return LabelStep::Stop; }
        let hwnd = self.window.hwnd();
        // Preserve this lease through a visibility transition, never find a
        // replacement container for it. No writes to background dialogs.
        if unsafe { IsWindowVisible(hwnd) } == 0 { return LabelStep::Keep; }
        // For a foreign process this reads User32's stored caption directly
        // instead of asking its possibly hung window procedure to answer.
        let n = unsafe { GetWindowTextW(hwnd, current.as_mut_ptr(), current.len() as i32) };
        if current.get(..n.max(0) as usize) == desired.split_last().map(|(_, v)| v) {
            return LabelStep::Keep;
        }
        // Cheap steady-state: no desktop enumeration when the label matches.
        // If overwriting, require the same sole container and check its mark
        // and the still-owned process handle again just before the message.
        if one_container(self.pid) != Candidate::One(self.window) || !self.matches() || !alive() {
            return LabelStep::Stop;
        }
        let mut changed = 0;
        // SAFETY: a bounded, synchronous, system-marshalled WM_SETTEXT with a
        // live NUL-terminated buffer; no hooks, focus changes or DLL injection.
        let delivered = unsafe {
            SendMessageTimeoutW(hwnd, WM_SETTEXT, 0, desired.as_ptr() as isize,
                SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT, WRITE_TIMEOUT_MS, &mut changed)
        };
        if delivered != 0 && changed != 0 { LabelStep::Keep } else { LabelStep::Retry }
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        // Clear our own marker if the same window still exists. The UUID has
        // no user data; there is no remote allocation to free on destruction.
        if self.matches() {
            unsafe { RemovePropW(self.window.hwnd(), self.key.as_ptr()); }
        }
    }
}

enum Phase {
    Discover(Instant),
    Follow { lease: Lease, failures: u8 },
    ReapOnly,
}
struct Job {
    child: Child,
    path: TempPath,
    phase: Phase,
    desired: Vec<u16>,
    current: Vec<u16>,
}
impl Job {
    fn next_tick(&mut self) -> Option<Duration> {
        let child = &self.child;
        let alive = || process_state(child.as_raw_handle()) == WAIT_TIMEOUT;
        if let Phase::Discover(deadline) = &self.phase {
            let pid = child.id();
            if Instant::now() >= *deadline {
                self.phase = Phase::ReapOnly;
            } else {
                match one_container(pid) {
                    Candidate::One(window) => {
                        // Bind the very first unique HWND even if MSTSC
                        // hasn't shown it. Never select a newer replacement.
                        self.phase = Lease::attach(pid, window, alive)
                            .map_or(Phase::ReapOnly, |lease| Phase::Follow { lease, failures: 0 });
                    }
                    Candidate::Uncertain => self.phase = Phase::ReapOnly,
                    _ => return Some(DISCOVER_EVERY),
                }
            }
        }
        let Phase::Follow { lease, failures } = &mut self.phase else { return None; };
        match lease.apply(&self.desired, &mut self.current, alive) {
            LabelStep::Keep => { *failures = 0; Some(CHECK_EVERY) }
            LabelStep::Retry if *failures < 3 => {
                *failures += 1;
                Some(CHECK_EVERY * (1 << *failures))
            }
            _ => { self.phase = Phase::ReapOnly; None }
        }
    }
}

fn process_state(handle: HANDLE) -> u32 {
    // SAFETY: every caller holds the exact process handle in a live Child.
    unsafe { WaitForSingleObject(handle, 0) }
}
fn timeout(delay: Duration) -> FILETIME {
    // Negative values are relative times in 100 ns intervals. All use sites
    // pass zero or a small constant interval; no wall-clock assumptions.
    let ticks = -(delay.as_nanos() as i64 / 100);
    FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 }
}

unsafe extern "system" fn ready(
    _: PTP_CALLBACK_INSTANCE, context: *mut c_void, wait: PTP_WAIT, reason: u32,
) {
    let raw = context.cast::<Job>();
    // SAFETY: exactly one native wait arm owns this box. A callback re-arms
    // at most once, only after dropping all borrows, or reclaims it on exit.
    unsafe {
        let (handle, delay, signaled) = {
            let job = &mut *raw;
            let handle = job.child.as_raw_handle();
            let state = process_state(handle);
            let delay = if reason == WAIT_TIMEOUT && state == WAIT_TIMEOUT {
                job.next_tick()
            } else { None };
            (handle, delay, state == WAIT_OBJECT_0)
        };
        if signaled {
            // No arm remains. Release any wait-object resources after the
            // callback, then the exact Child and its temporary RDP file.
            CloseThreadpoolWait(wait);
            let mut job = Box::from_raw(raw);
            job.phase = Phase::ReapOnly;
            drop(job);
        } else {
            let due = delay.map(timeout);
            // Reap-only uses a NULL timeout: nothing wakes until Child exit.
            // This must be last; a new callback can run immediately.
            SetThreadpoolWait(wait, handle, due.as_ref().map_or(ptr::null(), ptr::from_ref));
        }
    }
}

pub(crate) fn track(child: Child, path: TempPath, title: String) {
    let desired: Vec<_> = title.encode_utf16().take(MAX_LABEL_UTF16 + 1).chain(Some(0)).collect();
    let phase = if title.is_empty() || desired.len() > MAX_LABEL_UTF16 + 1 || title.chars().any(char::is_control) {
        Phase::ReapOnly
    } else { Phase::Discover(Instant::now() + DISCOVER_FOR) };
    // Read one extra code unit past a correct heading, so a longer existing
    // title with the same prefix never looks equal after truncation.
    let current = vec![0; desired.len() + 1];
    let first = matches!(phase, Phase::Discover(_)).then(|| timeout(Duration::ZERO));
    let handle = child.as_raw_handle();
    let raw = Box::into_raw(Box::new(Job { child, path, phase, desired, current }));
    // SAFETY: the callback exclusively owns the boxed state after the first
    // arm and retains the process handle and path until that process exits.
    unsafe {
        let wait = CreateThreadpoolWait(Some(ready), raw.cast(), ptr::null());
        if wait != 0 {
            SetThreadpoolWait(wait, handle, first.as_ref().map_or(ptr::null(), ptr::from_ref));
            return;
        }
        let job = Box::from_raw(raw);
        tracing::warn!("RDP title tracking unavailable; using process-exit cleanup only");
        fallback_reaper(job.child, job.path);
    }
}

fn fallback_reaper(child: Child, path: TempPath) {
    // Exceptional resource failure only. Never fail the already-started
    // session or remove its RDP file before the child has read it.
    let pending = std::sync::Arc::new(std::sync::Mutex::new(Some((child, path))));
    let worker = pending.clone();
    if std::thread::Builder::new().name("mstsc-exit-cleanup".into()).spawn(move || {
        if let Some((mut child, mut path)) = worker.lock().unwrap_or_else(|p| p.into_inner()).take() {
            if child.wait().is_err() { path.disable_cleanup(true); }
        }
    }).is_err() {
        if let Some((_, mut path)) = pending.lock().unwrap_or_else(|p| p.into_inner()).take() {
            // No cleanup worker could be started. Retain rather than unlink
            // early; the file is the already-generated metadata-only RDP.
            path.disable_cleanup(true);
            tracing::warn!("RDP cleanup waiter unavailable; temporary connection file retained");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::{BufRead, BufReader, Read, Write}, process::{Command, Stdio}};
    use windows_sys::Win32::{
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SetWindowTextW,
            ShowWindow, SW_SHOWNOACTIVATE, WNDCLASSW, WS_CAPTION, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP,
        },
    };

    fn wide(value: &str) -> Vec<u16> { value.encode_utf16().chain(Some(0)).collect() }

    struct Fixture(HWND);
    impl Fixture {
        fn new(class: &str, caption: &str) -> Self {
            let class = wide(class);
            let caption = wide(caption);
            // SAFETY: private test process, synthetic visible tool window;
            // no real mstsc, credentials, remote endpoint or activation.
            unsafe {
                let instance = GetModuleHandleW(ptr::null());
                let info = WNDCLASSW {
                    lpfnWndProc: Some(DefWindowProcW), hInstance: instance,
                    lpszClassName: class.as_ptr(), ..Default::default()
                };
                RegisterClassW(&info); // class may already exist for a second fixture
                let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(),
                    caption.as_ptr(), WS_POPUP | WS_CAPTION, 0, 0, 24, 24,
                    ptr::null_mut(), ptr::null_mut(), instance, ptr::null());
                assert!(!hwnd.is_null(), "could not create the test-only synthetic HWND");
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                Self(hwnd)
            }
        }
        fn title(&self) -> String {
            let mut text = [0; 128];
            let n = unsafe { GetWindowTextW(self.0, text.as_mut_ptr(), text.len() as i32) };
            String::from_utf16_lossy(&text[..n.max(0) as usize])
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) { unsafe { DestroyWindow(self.0); } }
    }

    #[test]
    fn only_one_synthetic_container_is_labelled_and_rewritten_names_are_fixed() {
        let pid = std::process::id();
        let work = Fixture::new(CLASS, "System title");
        let dialog = Fixture::new("PA_QualificationCredentialDialog", "Sensitive input fixture");
        let own = Container::inspect(work.0, pid).unwrap();
        assert_eq!(Container::inspect(work.0, pid ^ 1), None);
        assert_eq!(Container::inspect(dialog.0, pid), None);
        assert_eq!(one_container(pid), Candidate::One(own));
        let lease = Lease::attach(pid, own, || true).expect("synthetic HWND should accept a lease");
        let label = "测试连接 (example.invalid:3391)";
        let desired = wide(label);
        let mut current = vec![0; desired.len() + 1];
        assert_eq!(lease.apply(&desired, &mut current, || true), LabelStep::Keep);
        assert_eq!(work.title(), label);
        assert_eq!(dialog.title(), "Sensitive input fixture");

        // More than one container means no write. Once unique, a longer
        // same-prefix system rewrite must not be mistaken for our label.
        let duplicate = Fixture::new(CLASS, "Ambiguous container");
        assert_eq!(one_container(pid), Candidate::Uncertain);
        let rewritten = format!("{label} - Remote Desktop");
        unsafe { SetWindowTextW(work.0, wide(&rewritten).as_ptr()); }
        assert_eq!(lease.apply(&desired, &mut current, || true), LabelStep::Stop);
        assert_eq!(work.title(), rewritten);
        drop(duplicate);
        assert_eq!(lease.apply(&desired, &mut current, || true), LabelStep::Keep);
        assert_eq!(work.title(), label);

        // Same numeric HWND/thread/class but missing lease must still fail.
        // Destroy and recreate a separate container to check no inheritance.
        unsafe { RemovePropW(work.0, lease.key.as_ptr()); }
        assert_eq!(lease.apply(&desired, &mut current, || true), LabelStep::Stop);
        drop(work);
        let replacement = Fixture::new(CLASS, "New session");
        assert_eq!(lease.apply(&desired, &mut current, || true), LabelStep::Stop);
        assert_eq!(replacement.title(), "New session");
    }

    #[test]
    fn fixture_exit_when_stdin_closes() {
        if std::env::var_os("PA_SESSION_LABEL_EXIT_FIXTURE").is_some() {
            let _ = std::io::stdout().write_all(b"pa-session-label-fixture-ready\n");
            let _ = std::io::stdout().flush();
            let mut byte = [0];
            let _ = std::io::stdin().read(&mut byte);
        }
    }

    #[test]
    fn native_wait_keeps_the_temp_path_until_the_exact_child_exits() {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "session_labels::tests::fixture_exit_when_stdin_closes", "--nocapture"])
            .env("PA_SESSION_LABEL_EXIT_FIXTURE", "1")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (ready, signal) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut line = String::new();
            while output.read_line(&mut line).is_ok_and(|n| n != 0) {
                if line.contains("pa-session-label-fixture-ready") {
                    let _ = ready.send(());
                    break;
                }
                line.clear();
            }
        });
        assert!(signal.recv_timeout(Duration::from_secs(5)).is_ok(), "the wait fixture did not start");
        reader.join().unwrap();
        let input = child.stdin.take().unwrap();
        let temp = tempfile::NamedTempFile::new().unwrap().into_temp_path();
        let file = temp.to_path_buf();
        track(child, temp, String::new());
        assert!(file.exists(), "an active child must keep its connection file");
        drop(input);
        let deadline = Instant::now() + Duration::from_secs(5);
        while file.exists() {
            assert!(Instant::now() < deadline, "process exit did not reap its connection file");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
