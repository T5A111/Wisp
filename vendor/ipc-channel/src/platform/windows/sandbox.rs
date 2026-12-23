//! Wisp: processes for web pages that can reach almost nothing.
//!
//! Windows moves a handle between processes only for someone who may open the other
//! process, and whoever may do that owns the other process. So a page never opens the
//! browser (here called the keeper). It leaves the handles it sends in its own process,
//! where the keeper takes them. For the handles it receives it asks the keeper, which
//! hands over only what is waiting in a channel that this page reads from.
use super::*;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock},
};
use windows::{
    core::{HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{
            LocalFree, SetHandleInformation, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND,
            ERROR_INVALID_DATA,
            HANDLE_FLAG_INHERIT, HLOCAL, WIN32_ERROR,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W,
                GRANT_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_W,
            },
            EqualSid, GetAce,
            Isolation::{
                CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
                GetAppContainerFolderPath,
            },
            ACCESS_ALLOWED_ACE, ACE_FLAGS, ACL, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
            PSID, SECURITY_CAPABILITIES,
        },
        Storage::FileSystem::{
            FileNameInfo, GetFileInformationByHandleEx, GetFileType, FILE_GENERIC_EXECUTE,
            FILE_TYPE_PIPE,
        },
        System::{
            Console::{GetStdHandle, STD_ERROR_HANDLE},
            JobObjects::*,
            Pipes::{GetNamedPipeInfo, WaitNamedPipeW, NAMED_PIPE_MODE, PIPE_SERVER_END},
            Threading::*,
        },
    },
};

const CLAIM: u8 = 1;
const DONE: u8 = 0;
const FAILED: u8 = 255;
/// Messages of the browser itself have tags from here on.
pub const FIRST_TAG: u8 = 16;
const LONGEST: usize = 1 << 20;

type Handler = Box<dyn Fn(u8, &[u8]) + Send + Sync>;
type Greeting = Box<dyn Fn() -> Vec<(u8, Vec<u8>)> + Send + Sync>;

#[derive(Default)]
struct Keeper {
    /// Handles that wait in this process, by the channel they were sent to.
    held: Mutex<HashMap<String, HashSet<isize>>>,
    /// The running pages, and where to tell them something.
    pages: Mutex<HashMap<u32, Arc<Mutex<WinHandle>>>>,
}
struct Page {
    keeper: u32,
    ask: Mutex<WinHandle>,
}
enum Role {
    Keeper(Keeper),
    Page(Page),
}
static ROLE: OnceLock<Role> = OnceLock::new();
static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
static HANDLER: OnceLock<Handler> = OnceLock::new();
static GREETING: OnceLock<Greeting> = OnceLock::new();

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
fn error(code: WIN32_ERROR) -> WinError {
    WinError::from(code.to_hresult())
}
fn refused() -> WinError {
    error(ERROR_ACCESS_DENIED)
}
fn page() -> Option<&'static Page> {
    match ROLE.get() {
        Some(Role::Page(page)) => Some(page),
        _ => None,
    }
}
fn keeper() -> Option<&'static Keeper> {
    match ROLE.get() {
        Some(Role::Keeper(keeper)) => Some(keeper),
        _ => None,
    }
}

/// There are pages with few rights, or this is one.
pub(super) fn active() -> bool {
    ROLE.get().is_some()
}
/// The processes of the running pages.
pub fn pages() -> Vec<u32> {
    keeper().map_or(vec![], |keeper| lock(&keeper.pages).keys().copied().collect())
}

/// This process is a page with few rights.
pub fn in_page() -> bool {
    page().is_some()
}

/// Pages get a process with few rights each. Has to be called before the first channel
/// is made.
pub fn keep(program: PathBuf) {
    let _ = PROGRAM.set(program);
    let _ = ROLE.set(Role::Keeper(Keeper::default()));
}
pub fn keeping() -> bool {
    keeper().is_some()
}

/// What to do with messages from the other side: from the keeper in a page, from any page
/// in the keeper. Do not trust what a page says.
pub fn listen(handler: impl Fn(u8, &[u8]) + Send + Sync + 'static) {
    let _ = HANDLER.set(Box::new(handler));
}
/// What every new page is told first.
pub fn greet(greeting: impl Fn() -> Vec<(u8, Vec<u8>)> + Send + Sync + 'static) {
    let _ = GREETING.set(Box::new(greeting));
}
/// Tell the keeper something. Does nothing elsewhere.
pub fn report(tag: u8, data: &[u8]) {
    if let Some(page) = page() {
        let _ = ask(page, tag, data);
    }
}
/// Tell all pages something. Does nothing elsewhere.
pub fn tell(tag: u8, data: &[u8]) {
    let Some(keeper) = keeper() else { return };
    let pages: Vec<_> = lock(&keeper.pages).values().cloned().collect();
    for page in pages {
        // A page that does not listen must not hold up the browser. Its pipe is large
        // enough for the few and short messages there are.
        let _ = write_frame(&lock(&page), tag, data);
    }
}

fn write_frame(pipe: &WinHandle, tag: u8, data: &[u8]) -> Result<(), WinError> {
    let mut frame = Vec::with_capacity(data.len() + 5);
    frame.extend_from_slice(&(data.len() as u32).to_le_bytes());
    frame.push(tag);
    frame.extend_from_slice(data);
    let mut rest = &frame[..];
    while !rest.is_empty() {
        let mut done = 0;
        unsafe { WriteFile(pipe.as_raw(), Some(rest), Some(&mut done), None)? };
        rest = &rest[done as usize..];
    }
    Ok(())
}
fn read_frame(pipe: &WinHandle) -> Result<(u8, Vec<u8>), WinError> {
    let fill = |mut rest: &mut [u8]| -> Result<(), WinError> {
        while !rest.is_empty() {
            let mut done = 0;
            unsafe { ReadFile(pipe.as_raw(), Some(rest), Some(&mut done), None)? };
            if done == 0 {
                return Err(error(ERROR_BROKEN_PIPE));
            }
            rest = &mut rest[done as usize..];
        }
        Ok(())
    };
    let mut head = [0; 5];
    fill(&mut head)?;
    let length = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
    if length > LONGEST {
        return Err(error(ERROR_INVALID_DATA));
    }
    let mut data = vec![0; length];
    fill(&mut data)?;
    Ok((head[4], data))
}
fn ask(page: &Page, tag: u8, data: &[u8]) -> Result<Vec<u8>, WinError> {
    let pipe = lock(&page.ask);
    write_frame(&pipe, tag, data)?;
    match read_frame(&pipe)? {
        (DONE, answer) => Ok(answer),
        _ => Err(refused()),
    }
}
/// For the test: ask for handles that nobody sent, naming a channel that is really here.
/// True if the keeper gave one away.
#[doc(hidden)]
pub fn forge() -> bool {
    let Some(page) = page() else { return true };
    let (Ok((sender, receiver)), Ok((other, _end))) = (channel(), channel()) else {
        return true;
    };
    let own = receiver.reader.borrow().handle.as_raw().0 as isize;
    let wrong = [
        own,
        sender.handle.as_raw().0 as isize,
        other.handle.as_raw().0 as isize,
        0,
        -1,
    ];
    wrong
        .into_iter()
        .any(|reader| (1..500).any(|n| ask(page, CLAIM, &numbers([reader, n * 4])).is_ok()))
}
fn numbers(list: impl IntoIterator<Item = isize>) -> Vec<u8> {
    list.into_iter()
        .flat_map(|n| (n as i64).to_le_bytes())
        .collect()
}
fn from_numbers(data: &[u8]) -> Vec<isize> {
    data.chunks_exact(8)
        .map(|n| i64::from_le_bytes(n.try_into().unwrap()) as isize)
        .collect()
}

/// Both ends of a pipe have the same name, and no two pipes that exist do.
fn channel_name(pipe: HANDLE) -> Result<String, WinError> {
    // The length in bytes, then the name.
    let mut info = [0u32; 256];
    unsafe {
        if GetFileType(pipe) != FILE_TYPE_PIPE {
            return Err(error(ERROR_INVALID_DATA));
        }
        GetFileInformationByHandleEx(
            pipe,
            FileNameInfo,
            info.as_mut_ptr().cast(),
            mem::size_of_val(&info) as u32,
        )?;
    }
    let units = info[1..]
        .iter()
        .flat_map(|n| [*n as u16, (*n >> 16) as u16]);
    let name: Vec<u16> = units.take(info[0] as usize / 2).collect();
    Ok(String::from_utf16_lossy(&name))
}

/// Remember which handles the keeper has sent to itself through this channel.
pub(super) fn hold(sender: &WinHandle, handles: Vec<isize>) -> Result<(), WinError> {
    if let Some(keeper) = keeper() {
        let name = channel_name(sender.as_raw())?;
        lock(&keeper.held).entry(name).or_default().extend(handles);
    }
    Ok(())
}
/// True if all of them were waiting in this channel. They no longer are.
fn release(keeper: &Keeper, name: &str, handles: &[isize]) -> bool {
    let mut held = lock(&keeper.held);
    let Some(waiting) = held.get_mut(name) else {
        return false;
    };
    let fine = handles.iter().all(|handle| waiting.remove(handle));
    if waiting.is_empty() {
        held.remove(name);
    }
    fine
}

/// Close what waits in channels that no longer exist: nobody can ask for it any more.
fn sweep(keeper: &Keeper) {
    let names: Vec<String> = lock(&keeper.held).keys().cloned().collect();
    for name in names.into_iter().filter(|name| name.starts_with("\\rust-ipc-")) {
        let path = HSTRING::from(format!("\\\\.\\pipe{name}"));
        let gone = unsafe {
            !WaitNamedPipeW(&path, 1).as_bool() && GetLastError() == ERROR_FILE_NOT_FOUND
        };
        let handles = gone.then(|| lock(&keeper.held).remove(&name)).flatten();
        for handle in handles.into_iter().flatten() {
            drop(WinHandle::new(HANDLE(handle as _)));
        }
    }
}
/// How many handles wait in channels.
#[doc(hidden)]
pub fn waiting() -> usize {
    keeper().map_or(0, |keeper| lock(&keeper.held).values().map(HashSet::len).sum())
}

/// How the handles of a message come to this process.
pub(super) enum Way {
    /// They are in this process, which may be this one.
    From(u32),
    /// The keeper already brought them here.
    Brought(Vec<isize>),
}
pub(super) fn way(receiver: &WinHandle, holder: u32, handles: &[isize]) -> Result<Way, WinError> {
    let own = holder == *CURRENT_PROCESS_ID;
    match ROLE.get() {
        Some(Role::Keeper(keeper)) => {
            // A page can claim anything about where its handles are.
            let fine = if own {
                release(keeper, &channel_name(receiver.as_raw())?, handles)
            } else {
                lock(&keeper.pages).contains_key(&holder)
            };
            if !fine {
                return Err(refused());
            }
        }
        Some(Role::Page(page)) if !own => {
            if holder != page.keeper {
                return Err(refused());
            }
            let list = [receiver.as_raw().0 as isize];
            let list = list.into_iter().chain(handles.iter().copied());
            let answer = from_numbers(&ask(page, CLAIM, &numbers(list))?);
            if answer.len() != handles.len() {
                return Err(error(ERROR_INVALID_DATA));
            }
            return Ok(Way::Brought(answer));
        }
        _ => {}
    }
    Ok(Way::From(holder))
}

/// A page wants handles that wait in a channel. It has to show that it reads from it.
fn claim(keeper: &Keeper, process: &WinHandle, data: &[u8]) -> Result<Vec<u8>, WinError> {
    let list = from_numbers(data);
    let (reader, handles) = list.split_first().ok_or(error(ERROR_INVALID_DATA))?;
    let mut copy = INVALID_HANDLE_VALUE;
    let name = unsafe {
        DuplicateHandle(
            process.as_raw(),
            HANDLE(*reader as _),
            GetCurrentProcess(),
            &mut copy,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )?;
        let copy = WinHandle::new(copy);
        let mut flags = NAMED_PIPE_MODE(0);
        GetNamedPipeInfo(copy.as_raw(), Some(&mut flags), None, None, None)?;
        if flags.0 & PIPE_SERVER_END.0 == 0 {
            return Err(refused());
        }
        channel_name(copy.as_raw())?
    };
    if !release(keeper, &name, handles) {
        return Err(refused());
    }
    let mut moved = vec![];
    for handle in handles {
        let mut there = INVALID_HANDLE_VALUE;
        unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                HANDLE(*handle as _),
                process.as_raw(),
                &mut there,
                0,
                false,
                DUPLICATE_CLOSE_SOURCE | DUPLICATE_SAME_ACCESS,
            )?;
        }
        moved.push(there.0 as isize);
    }
    Ok(numbers(moved))
}

fn serve(pid: u32, process: WinHandle, pipe: WinHandle) {
    let Some(keeper) = keeper() else { return };
    while let Ok((tag, data)) = read_frame(&pipe) {
        let answer = if tag == CLAIM {
            claim(keeper, &process, &data)
        } else {
            if tag >= FIRST_TAG {
                if let Some(handler) = HANDLER.get() {
                    handler(tag, &data);
                }
            }
            Ok(vec![])
        };
        let done = match answer {
            Ok(data) => write_frame(&pipe, DONE, &data),
            Err(_) => write_frame(&pipe, FAILED, &[]),
        };
        if done.is_err() {
            break;
        }
    }
    lock(&keeper.pages).remove(&pid);
    sweep(keeper);
}

/// Two ends of a blocking pipe. The second one can be inherited.
fn pair() -> Result<(WinHandle, WinHandle), WinError> {
    let name = make_pipe_name(&make_pipe_id());
    unsafe {
        let server = CreateNamedPipeA(
            PCSTR::from_raw(name.as_ptr().cast()),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            PIPE_BUFFER_SIZE as u32,
            PIPE_BUFFER_SIZE as u32,
            0,
            None,
        )?;
        Ok((WinHandle::new(server), open_for_page(&name)?))
    }
}
fn open_for_page(name: &CString) -> Result<WinHandle, WinError> {
    unsafe {
        let client = WinHandle::new(CreateFileA(
            PCSTR::from_raw(name.as_ptr().cast()),
            FILE_GENERIC_WRITE.0 | FILE_GENERIC_READ.0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )?);
        SetHandleInformation(client.as_raw(), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)?;
        Ok(client)
    }
}

/// The name under which Windows knows the rights of all pages.
struct Container(PSID);
unsafe impl Send for Container {}
unsafe impl Sync for Container {}
fn container() -> Result<PSID, WinError> {
    static CONTAINER: OnceLock<Container> = OnceLock::new();
    if let Some(found) = CONTAINER.get() {
        return Ok(found.0);
    }
    let name = HSTRING::from("Wisp.Page");
    let sid = unsafe {
        let sid = DeriveAppContainerSidFromAppContainerName(&name)?;
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(sid, &mut text)?;
        // It stays registered. Registering it again disturbs the pages that another
        // window starts in that moment.
        if GetAppContainerFolderPath(PCWSTR(text.0)).is_err() {
            let _ = CreateAppContainerProfile(&name, &name, &name, None);
        }
        LocalFree(Some(HLOCAL(text.0.cast())));
        sid
    };
    Ok(CONTAINER.get_or_init(|| Container(sid)).0)
}

/// Let pages read and run a file, or list a folder.
pub fn allow(path: &Path) -> Result<(), WinError> {
    let sid = container()?;
    let name = HSTRING::from(path);
    let rights = (FILE_GENERIC_READ | FILE_GENERIC_EXECUTE).0;
    unsafe {
        let (mut old, mut all) = (ptr::null_mut::<ACL>(), PSECURITY_DESCRIPTOR::default());
        GetNamedSecurityInfoW(
            &name,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut old),
            None,
            &mut all,
        )
        .ok()?;
        let known = !old.is_null()
            && (0..u32::from((*old).AceCount)).any(|i| {
                let mut ace = ptr::null_mut();
                if GetAce(old, i, &mut ace).is_err() {
                    return false;
                }
                let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
                (*ace).Header.AceType == 0
                    && (*ace).Mask & rights == rights
                    && EqualSid(PSID(ptr::addr_of_mut!((*ace).SidStart).cast()), sid).is_ok()
            });
        let mut result = Ok(());
        // Without a list everybody has access.
        if !known && !old.is_null() {
            let entry = EXPLICIT_ACCESS_W {
                grfAccessPermissions: rights,
                grfAccessMode: GRANT_ACCESS,
                grfInheritance: ACE_FLAGS(0),
                Trustee: TRUSTEE_W {
                    TrusteeForm: TRUSTEE_IS_SID,
                    ptstrName: PWSTR(sid.0.cast()),
                    ..Default::default()
                },
            };
            let mut new = ptr::null_mut();
            result = SetEntriesInAclW(Some(&[entry]), Some(old), &mut new).ok();
            if result.is_ok() {
                result = SetNamedSecurityInfoW(
                    &name,
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    Some(new),
                    None,
                )
                .ok();
                LocalFree(Some(HLOCAL(new.cast())));
            }
        }
        LocalFree(Some(HLOCAL(all.0)));
        result
    }
}

/// A running page. Its process ends with this.
pub struct Child {
    process: WinHandle,
    _job: WinHandle,
    pid: u32,
}
impl Child {
    pub fn id(&self) -> u32 {
        self.pid
    }
    /// How the page ended, or nothing while it runs.
    pub fn status(&self) -> Option<u32> {
        let mut code = 0;
        unsafe {
            let ended = WaitForSingleObject(self.process.as_raw(), 0) != WAIT_TIMEOUT;
            GetExitCodeProcess(self.process.as_raw(), &mut code).ok()?;
            ended.then_some(code)
        }
    }
    /// Pages end by themselves when their channels close. One that does not is ended.
    pub fn wait(&mut self) {
        unsafe {
            if WaitForSingleObject(self.process.as_raw(), 5000) == WAIT_TIMEOUT {
                let _ = TerminateProcess(self.process.as_raw(), 1);
            }
        }
    }
}

/// Start the program as a page: `--content-process <token>`. `bootstrap` is the
/// name of the one-shot server that waits for it.
pub fn spawn(bootstrap: &str) -> Result<Child, WinError> {
    let keeper = keeper().ok_or_else(refused)?;
    let first = open_for_page(&make_pipe_name(
        &Uuid::parse_str(bootstrap).map_err(|_| error(ERROR_INVALID_DATA))?,
    ))?;
    let (asked, ask) = pair()?;
    let (news, listen) = pair()?;
    let mut handles = vec![first.as_raw(), ask.as_raw(), listen.as_raw()];
    // Panics of a page are worth reading.
    let errors = unsafe { GetStdHandle(STD_ERROR_HANDLE) }.unwrap_or_default();
    let errors = (!errors.is_invalid())
        .then(|| dup_handle(&mem::ManuallyDrop::new(WinHandle::new(errors))).ok())
        .flatten();
    if let Some(errors) = &errors {
        unsafe {
            SetHandleInformation(errors.as_raw(), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)?;
        }
        handles.push(errors.as_raw());
    }
    let number = |h: &WinHandle| h.as_raw().0 as isize;
    let program = PROGRAM.get().ok_or_else(refused)?;
    let line = format!(
        "\"{}\" --content-process {}:{}:{}:{}",
        program.display(),
        number(&first),
        number(&ask),
        number(&listen),
        *CURRENT_PROCESS_ID
    );
    let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();

    let job = unsafe {
        let job = WinHandle::new(CreateJobObjectW(None, PCWSTR::null())?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        SetInformationJobObject(
            job.as_raw(),
            JobObjectExtendedLimitInformation,
            ptr::addr_of!(limits).cast(),
            mem::size_of_val(&limits) as u32,
        )?;
        let screen = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: JOB_OBJECT_UILIMIT_HANDLES
                | JOB_OBJECT_UILIMIT_READCLIPBOARD
                | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
                | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                | JOB_OBJECT_UILIMIT_GLOBALATOMS
                | JOB_OBJECT_UILIMIT_DESKTOP
                | JOB_OBJECT_UILIMIT_EXITWINDOWS,
        };
        SetInformationJobObject(
            job.as_raw(),
            JobObjectBasicUIRestrictions,
            ptr::addr_of!(screen).cast(),
            mem::size_of_val(&screen) as u32,
        )?;
        job
    };

    // No capability at all: no network, no files of the user, no other programs.
    let mut rights = SECURITY_CAPABILITIES {
        AppContainerSid: container()?,
        ..Default::default()
    };
    const RELOCATE: u64 = 1 << 8;
    const HEAP: u64 = 1 << 12;
    const BOTTOM_UP: u64 = 1 << 16;
    const ENTROPY: u64 = 1 << 20;
    const NO_EXTENSIONS: u64 = 1 << 32;
    const NO_REMOTE_IMAGES: u64 = 1 << 52;
    const NO_LOW_IMAGES: u64 = 1 << 56;
    let mut guards =
        RELOCATE | HEAP | BOTTOM_UP | ENTROPY | NO_EXTENSIONS | NO_REMOTE_IMAGES | NO_LOW_IMAGES;
    let mut children: u32 = 1; // PROCESS_CREATION_CHILD_PROCESS_RESTRICTED

    let mut about = PROCESS_INFORMATION::default();
    unsafe {
        let mut size = 0;
        let _ = InitializeProcThreadAttributeList(None, 4, None, &mut size);
        let mut room = vec![0usize; size.div_ceil(mem::size_of::<usize>())];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(room.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(list), 4, None, &mut size)?;
        let set = |what: u32, value: *mut std::ffi::c_void, size| {
            UpdateProcThreadAttribute(list, 0, what as usize, Some(value), size, None, None)
        };
        let ready = set(
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
            ptr::addr_of_mut!(rights).cast(),
            mem::size_of_val(&rights),
        )
        .and_then(|()| {
            set(
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                handles.as_mut_ptr().cast(),
                mem::size_of_val(&handles[..]),
            )
        })
        .and_then(|()| {
            set(
                PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
                ptr::addr_of_mut!(guards).cast(),
                8,
            )
        })
        .and_then(|()| {
            set(
                PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY,
                ptr::addr_of_mut!(children).cast(),
                4,
            )
        });
        let started = ready.and_then(|()| {
            let mut start = STARTUPINFOEXW::default();
            start.StartupInfo.cb = mem::size_of::<STARTUPINFOEXW>() as u32;
            start.lpAttributeList = list;
            if let Some(errors) = &errors {
                start.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
                start.StartupInfo.hStdError = errors.as_raw();
            }
            CreateProcessW(
                &HSTRING::from(program.as_path()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                true,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | DETACHED_PROCESS,
                None,
                PCWSTR::null(),
                &start.StartupInfo,
                &mut about,
            )
        });
        DeleteProcThreadAttributeList(list);
        started?;
    }
    let (process, thread) = (
        WinHandle::new(about.hProcess),
        WinHandle::new(about.hThread),
    );
    let pid = about.dwProcessId;
    let begin = || -> Result<(), WinError> {
        unsafe { AssignProcessToJobObject(job.as_raw(), process.as_raw())? };
        let news = Arc::new(Mutex::new(news));
        if let Some(greeting) = GREETING.get() {
            for (tag, data) in greeting() {
                write_frame(&lock(&news), tag, &data)?;
            }
        }
        lock(&keeper.pages).insert(pid, news);
        let copy = dup_handle(&process)?;
        thread::Builder::new()
            .name("PageKeeper".into())
            .spawn(move || serve(pid, copy, asked))
            .map_err(|_| refused())?;
        if unsafe { ResumeThread(thread.as_raw()) } == u32::MAX {
            return Err(WinError::from_thread());
        }
        Ok(())
    };
    if let Err(e) = begin() {
        lock(&keeper.pages).remove(&pid);
        unsafe {
            let _ = TerminateProcess(process.as_raw(), 1);
        }
        return Err(e);
    }
    Ok(Child {
        process,
        _job: job,
        pid,
    })
}

/// The first thing that a page does. Returns the token for the one-shot server.
pub fn enter(token: &str) -> Option<String> {
    let list: Vec<isize> = token.split(':').map_while(|n| n.parse().ok()).collect();
    let [first, ask, listen, keeper] = list[..] else {
        return None;
    };
    let handle = |n: isize| WinHandle::new(HANDLE(n as _));
    let page = Page {
        keeper: keeper as u32,
        ask: Mutex::new(handle(ask)),
    };
    ROLE.set(Role::Page(page)).ok()?;
    let news = handle(listen);
    thread::Builder::new()
        .name("PageNews".into())
        .spawn(move || {
            while let Ok((tag, data)) = read_frame(&news) {
                if let Some(handler) = HANDLER.get() {
                    handler(tag, &data);
                }
            }
        })
        .ok()?;
    Some(format!("handle:{first}"))
}
/// The end of the one-shot server's channel that came with the process.
pub(super) fn inherited(name: &str) -> Option<WinHandle> {
    let number: isize = name.strip_prefix("handle:")?.parse().ok()?;
    page().map(|_| WinHandle::new(HANDLE(number as _)))
}
