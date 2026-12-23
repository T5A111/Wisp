//! Desktop measurements on public pages: memory by owner, CPU and scroll pacing.
//! Run one process per comparison. Set WISP_FP to a comma separated site list.
use super::*;

#[repr(C)]
#[derive(Default)]
struct Counters {
    size: u32,
    faults: u32,
    // peak ws, ws, peak paged, paged, peak nonpaged, nonpaged, pagefile, peak pagefile, private,
    // private working set (Task Manager's figure), shared commit
    values: [usize; 11],
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32GetProcessMemoryInfo(process: isize, out: *mut Counters, size: u32) -> i32;
    fn K32QueryWorkingSetEx(process: isize, pages: *mut [usize; 2], size: u32) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
    fn Thread32First(snapshot: isize, entry: *mut [u32; 7]) -> i32;
    fn Thread32Next(snapshot: isize, entry: *mut [u32; 7]) -> i32;
    fn OpenThread(access: u32, inherit: i32, id: u32) -> isize;
    fn GetThreadTimes(t: isize, a: *mut u64, b: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    fn GetThreadDescription(t: isize, name: *mut *mut u16) -> i32;
    fn CloseHandle(handle: isize) -> i32;
    fn GetProcessTimes(p: isize, a: *mut u64, b: *mut u64, kernel: *mut u64, user: *mut u64)
    -> i32;
}

pub(super) fn idle_cpu() -> f64 {
    cpu_ms()
}
fn cpu_ms() -> f64 {
    let mut t = [0u64; 4];
    let [a, b, k, u] = &mut t;
    // SAFETY: The pseudo handle is always valid and each FILETIME is 8 bytes.
    assert_ne!(
        unsafe { GetProcessTimes(GetCurrentProcess(), a, b, k, u) },
        0
    );
    (t[2] + t[3]) as f64 / 10_000.
}

/// CPU milliseconds by thread, keyed by id. With those of sandboxed pages.
pub(super) fn threads() -> std::collections::HashMap<u32, (String, f64)> {
    let mut out = std::collections::HashMap::new();
    let pages = ipc_channel::sandbox::pages();
    // SAFETY: Handles come from the calls above their use and are closed once.
    // THREADENTRY32 is seven u32 fields and starts with its own size.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(4, 0);
        let mut entry = [28u32, 0, 0, 0, 0, 0, 0];
        let mut more = Thread32First(snapshot, &mut entry);
        while more != 0 {
            if entry[3] == std::process::id() || pages.contains(&entry[3]) {
                let handle = OpenThread(0x0800, 0, entry[2]);
                let mut t = [0u64; 4];
                let [a, b, k, u] = &mut t;
                if handle != 0 && GetThreadTimes(handle, a, b, k, u) != 0 {
                    let mut name = std::ptr::null_mut();
                    let mut label = String::new();
                    if GetThreadDescription(handle, &mut name) >= 0 && !name.is_null() {
                        let len = (0..64).take_while(|&i| *name.add(i) != 0).count();
                        label = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
                    }
                    out.insert(entry[2], (label, (t[2] + t[3]) as f64 / 10_000.));
                }
                CloseHandle(handle);
            }
            more = Thread32Next(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    out
}

pub(super) fn busiest(
    before: &std::collections::HashMap<u32, (String, f64)>,
    seconds: f64,
) -> String {
    let mut rows = std::collections::BTreeMap::<String, f64>::new();
    for (id, (name, ms)) in threads() {
        *rows.entry(name).or_default() += ms - before.get(&id).map_or(0., |b| b.1);
    }
    let mut rows: Vec<_> = rows.into_iter().collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1));
    rows.iter()
        .take(9)
        .map(|(n, ms)| format!("{n}={:.0}%", ms / seconds / 10.))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Working set, private working set and private commit in MiB.
pub(super) fn usage() -> [f64; 3] {
    let size = std::mem::size_of::<Counters>() as u32;
    let mut c = Counters {
        size,
        ..Default::default()
    };
    // SAFETY: The output matches PROCESS_MEMORY_COUNTERS_EX2 and its size.
    assert_ne!(
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, size) },
        0
    );
    [c.values[1], c.values[9], c.values[8]].map(|n| n as f64 / 1048576.)
}

fn spin(events: &mut EventLoop<Event>, app: &mut App, ms: u64) {
    let start = Instant::now();
    pump_until(events, app, "wait", |h| {
        // A minimized window stops painting and would look falsely idle.
        if h.window.is_minimized() == Some(true) {
            println!("Window restored");
            h.window.set_minimized(false);
        }
        start.elapsed() >= Duration::from_millis(ms)
    });
}

/// Resident private memory grouped by the reservation it belongs to.
fn resident(label: &str) {
    use windows_sys::Win32::System::Memory::*;
    let mut cursor = 0usize;
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let len = std::mem::size_of_val(&info);
    let mut groups = std::collections::BTreeMap::<usize, (usize, usize, usize, u32)>::new();
    // SAFETY: Only address metadata of this process is queried.
    while unsafe { VirtualQuery(cursor as *const _, &mut info, len) } == len {
        if info.State != MEM_FREE && info.Type == MEM_PRIVATE {
            let g = groups.entry(info.AllocationBase as usize).or_default();
            g.0 += info.RegionSize;
            if info.State == MEM_COMMIT {
                g.1 += info.RegionSize;
                g.3 |= info.Protect;
                for start in (0..info.RegionSize).step_by(4096 * 512) {
                    let count = ((info.RegionSize - start) / 4096).min(512);
                    let mut pages: Vec<[usize; 2]> = (0..count)
                        .map(|i| [info.BaseAddress as usize + start + i * 4096, 0])
                        .collect();
                    // SAFETY: Each entry names one page and receives its attributes.
                    unsafe {
                        K32QueryWorkingSetEx(
                            GetCurrentProcess(),
                            pages.as_mut_ptr(),
                            (count * 16) as u32,
                        )
                    };
                    g.2 += pages.iter().filter(|p| p[1] & 1 != 0).count() * 4096;
                }
            }
        }
        let next = info.BaseAddress as usize + info.RegionSize;
        if next <= cursor {
            break;
        }
        cursor = next;
    }
    let mut kinds = std::collections::BTreeMap::<String, [usize; 4]>::new();
    for (base, (reserved, committed, live, protect)) in groups {
        let kind = if protect & PAGE_WRITECOMBINE != 0 {
            "gpu".into()
        } else if protect & (PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE) != 0 {
            "code".into()
        } else if protect & PAGE_GUARD != 0 {
            "stack".into()
        } else if reserved == 1 << 20 && base % (1 << 20) == 0 {
            "gc chunk 1MiB".into()
        } else {
            format!("reserve 2^{} KiB", (reserved >> 10).max(1).ilog2())
        };
        let k = kinds.entry(kind).or_default();
        k[0] += 1;
        k[1] += reserved;
        k[2] += committed;
        k[3] += live;
    }
    for (kind, [count, reserved, committed, live]) in kinds {
        if live > 1 << 20 {
            println!(
                "  res {label} {kind}: n={count} reserved={} committed={} resident={}",
                reserved >> 20,
                committed >> 20,
                live >> 20
            );
        }
    }
}

fn report(events: &mut EventLoop<Event>, app: &mut App, label: &str) {
    let [ws, task, private] = usage();
    println!(
        "FP {label} task={task:.0} ws={ws:.0} private={private:.0} cpu_s={:.1} live={}",
        cpu_ms() / 1000.,
        live(app.host.as_ref().unwrap())
    );
    if std::env::var_os("WISP_FP_RES").is_some() {
        resident(label);
    }
    if std::env::var_os("WISP_FP_PATHS").is_some() {
        paths(events, app, label);
    }
    if std::env::var_os("WISP_FP_DETAIL").is_some() {
        memory_sample(events, app, label);
    }
}

/// Largest report paths with URLs folded, so per-page totals stay readable.
fn paths(events: &mut EventLoop<Event>, app: &mut App, label: &str) {
    let (tx, rx) = std::sync::mpsc::channel::<libservo::profile_traits::mem::MemoryReportResult>();
    let callback = servo_base::generic_channel::GenericCallback::new(move |result| {
        if let Ok(report) = result {
            let _ = tx.send(report);
        }
    })
    .unwrap();
    app.host
        .as_ref()
        .unwrap()
        .servo
        .create_memory_report(callback);
    let mut report = None;
    pump_until(events, app, "memory report", |_| {
        report = rx.try_recv().ok();
        report.is_some()
    });
    let mut sizes = std::collections::BTreeMap::<String, usize>::new();
    for r in report.unwrap().results.into_iter().flat_map(|p| p.reports) {
        let path: Vec<_> = r
            .path
            .iter()
            .map(|s| if s.contains("://") { "url" } else { s.as_str() })
            .collect();
        *sizes
            .entry(format!("{:?} {}", r.kind, path.join("/")))
            .or_default() += r.size;
    }
    let mut sizes: Vec<_> = sizes.into_iter().filter(|(_, n)| *n > 1 << 20).collect();
    sizes.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (path, n) in sizes.iter().take(45) {
        println!("  {label} {:7.1} {path}", *n as f64 / 1048576.);
    }
}

fn script(events: &mut EventLoop<Event>, app: &mut App, source: &str) -> String {
    let out = Rc::new(std::cell::RefCell::new(None));
    let signal = out.clone();
    app.host
        .as_ref()
        .unwrap()
        .view
        .evaluate_javascript(source, move |v| {
            signal.replace(Some(match v {
                Ok(libservo::JSValue::String(s)) => s,
                other => format!("{other:?}"),
            }));
        });
    pump_until(events, app, "script", |_| out.borrow().is_some());
    out.take().unwrap()
}

/// Scroll like a wheel and record the time between painted page frames.
fn scroll(events: &mut EventLoop<Event>, app: &mut App, label: &str) {
    app.host.as_ref().unwrap().window.set_minimized(false);
    spin(events, app, 300);
    let host = app.host.as_mut().unwrap();
    let v = host.viewport;
    host.cursor = DevicePoint::new(
        (v.x + v.size.width / 2) as f32,
        (v.y + v.size.height / 2) as f32,
    );
    let before = threads();
    let (cpu, start) = (cpu_ms(), Instant::now());
    let (mut last, mut paints, mut next) = (Instant::now(), host.page_paints, 0);
    let mut gaps = vec![];
    while start.elapsed() < Duration::from_secs(4) {
        events.pump_app_events(Some(Duration::from_millis(1)), app);
        let host = app.host.as_mut().unwrap();
        if host.page_paints != paints {
            paints = host.page_paints;
            gaps.push(last.elapsed().as_secs_f64() * 1000.);
            last = Instant::now();
        }
        if start.elapsed().as_millis() / 16 > next {
            next = start.elapsed().as_millis() / 16;
            let down = (next / 60) % 2 == 0;
            host.input(InputEvent::Wheel(WheelEvent::new(
                WheelDelta {
                    x: 0.,
                    y: if down { -40. } else { 40. },
                    z: 0.,
                    mode: WheelMode::DeltaPixel,
                },
                host.point().into(),
                Modifiers::empty(),
            )));
        }
    }
    println!("Threads {label} {}", busiest(&before, 4.));
    gaps.sort_by(f64::total_cmp);
    if gaps.is_empty() {
        println!("Scroll {label} no frames");
        return;
    }
    println!(
        "Scroll {label} frames={} p50={:.1} p95={:.1} max={:.1} cpu={:.0}%",
        gaps.len(),
        gaps[gaps.len() / 2],
        gaps[gaps.len() * 95 / 100],
        gaps[gaps.len() - 1],
        (cpu_ms() - cpu) / 40.
    );
}

#[test]
#[ignore = "Public page memory and pacing measurement"]
fn footprint() {
    let sites = std::env::var("WISP_FP").unwrap_or_else(|_| "wiki,gamer,github".into());
    super::login::end_with_program();
    let mut events = EventLoop::<Event>::with_user_event()
        .with_any_thread(true)
        .build()
        .unwrap();
    let mut app = App {
        url: Url::parse("wisp:home").unwrap(),
        waker: Waker::new(events.create_proxy()),
        host: None,
        error: None,
    };
    pump_until(&mut events, &mut app, "start", |_| true);
    let _ = app
        .host
        .as_ref()
        .unwrap()
        .window
        .request_inner_size(LogicalSize::new(1920, 1032));
    spin(&mut events, &mut app, 2500);
    report(&mut events, &mut app, "home");
    let mut ids = vec![];
    for site in sites.split(',') {
        let url = match site {
            "wiki" => "https://zh.wikipedia.org/wiki/Wikipedia:%E9%A6%96%E9%A1%B5",
            "gamer" => "https://www.gamer.com.tw/",
            "github" => "https://github.com/servo/servo",
            "youtube" => "https://www.youtube.com/",
            other => other,
        };
        let id = app
            .host
            .as_mut()
            .unwrap()
            .open_tab(Url::parse(url).unwrap(), false);
        ids.push(id);
        spin(&mut events, &mut app, 11_000);
        let host = app.host.as_mut().unwrap();
        println!(
            "Page {site} {:?} {:?}",
            host.view.load_status(),
            host.view.page_title()
        );
        capture_overlay(host, &format!("fp-{site}"));
        report(&mut events, &mut app, site);
        println!(
            "Masks {site} {}",
            script(&mut events, &mut app, include_str!("../../tests/masks.js"))
        );
        let cpu = cpu_ms();
        spin(&mut events, &mut app, 3000);
        println!("Idle {site} cpu={:.1}%", (cpu_ms() - cpu) / 30.);
        scroll(&mut events, &mut app, site);
    }
    let first = ids[0];
    let start = Instant::now();
    app.host.as_mut().unwrap().activate(first);
    app.host.as_mut().unwrap().draw();
    println!("Switch ms={:.1}", start.elapsed().as_secs_f64() * 1000.);
    spin(&mut events, &mut app, 6000);
    report(&mut events, &mut app, "background");
    let before = threads();
    let cpu = cpu_ms();
    spin(&mut events, &mut app, 4000);
    println!("Threads all {}", busiest(&before, 4.));
    println!("Idle all cpu={:.1}%", (cpu_ms() - cpu) / 40.);
    if std::env::var_os("WISP_FP_GC").is_some() {
        let host = app.host.as_mut().unwrap();
        let id = host.open_tab(Url::parse("about:memory").unwrap(), false);
        spin(&mut events, &mut app, 1500);
        let cpu = cpu_ms();
        let out = script(
            &mut events,
            &mut app,
            "navigator.servo.garbageCollectAllContexts(); 'sent'",
        );
        spin(&mut events, &mut app, 3000);
        println!("GC {out} cpu_ms={:.0}", cpu_ms() - cpu);
        app.host.as_mut().unwrap().action(Action::CloseTab(id));
        app.host.as_mut().unwrap().activate(first);
        spin(&mut events, &mut app, 1500);
        report(&mut events, &mut app, "collected");
    }
    for id in &ids[1..] {
        app.host.as_mut().unwrap().action(Action::CloseTab(*id));
    }
    spin(&mut events, &mut app, 8000);
    report(&mut events, &mut app, "closed");
}
