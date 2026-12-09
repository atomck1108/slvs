//! Пределы агента на Windows: Job Object на дерево процессов агента (`claude` и всё, что он запустит,
//! попадает в job по наследству). Предел памяти дерева — `JOB_OBJECT_LIMIT_JOB_MEMORY` (выделение сверх
//! него не удаётся, команда падает с ошибкой памяти), приоритет — `BELOW_NORMAL_PRIORITY_CLASS`,
//! `KILL_ON_JOB_CLOSE` — дерево не переживёт сессию. Job агента вложен в общий job панели с пределом
//! всех агентов вместе (вложенные job'ы — Windows 8+; не вышло — job агента сам по себе).
//!
//! Процесс попадает в job сразу после запуска; что он успел запустить до этого (`claude.cmd` → node),
//! панель находит по родителю в снимке процессов и кладёт туда же.

use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PRIORITY_CLASS,
};
use windows_sys::Win32::System::Threading::{OpenProcess, BELOW_NORMAL_PRIORITY_CLASS, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

/// Job Object; закрытие убивает дерево (у job агента).
pub struct Job(HANDLE);

// SAFETY: HANDLE job'а — просто дескриптор ядра, им можно пользоваться из любого потока.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: дескриптор наш и закрывается один раз.
        unsafe { CloseHandle(self.0) };
    }
}

fn set_limits(job: HANDLE, limit_mb: u64, kill_on_close: bool) -> bool {
    // SAFETY: структура из нулей — допустимое значение; размер передаётся верный.
    unsafe {
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        let mut flags = JOB_OBJECT_LIMIT_PRIORITY_CLASS;
        if kill_on_close {
            flags |= JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        }
        if limit_mb > 0 {
            flags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
            info.JobMemoryLimit = (limit_mb as usize).saturating_mul(1024 * 1024);
        }
        info.BasicLimitInformation.LimitFlags = flags;
        info.BasicLimitInformation.PriorityClass = BELOW_NORMAL_PRIORITY_CLASS;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32) != 0
    }
}

fn create() -> Option<Job> {
    // SAFETY: безымянный job с атрибутами по умолчанию.
    let h = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    (!h.is_null()).then_some(Job(h))
}

/// Общий job всех агентов (предел меняется вместе с настройкой).
fn total(total_mb: u64) -> Option<&'static Job> {
    static TOTAL: OnceLock<Option<Job>> = OnceLock::new();
    static LAST: Mutex<Option<u64>> = Mutex::new(None);
    let job = TOTAL.get_or_init(create).as_ref()?;
    let mut last = LAST.lock().unwrap();
    if *last != Some(total_mb) && set_limits(job.0, total_mb, false) {
        *last = Some(total_mb);
    }
    Some(job)
}

/// Кладёт процесс `pid` в свой job с пределом `cap_mb` (и в общий с `total_mb`). Ошибка — текстом для журнала.
pub fn attach(pid: u32, cap_mb: u64, total_mb: u64) -> Result<Job, String> {
    // SAFETY: открываем свой только что запущенный процесс; дескриптор закрывается ниже.
    let proc = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
    if proc.is_null() {
        return Err(format!("OpenProcess {pid}: {}", std::io::Error::last_os_error()));
    }
    let res = (|| {
        let mut nested = false;
        if total_mb > 0 {
            if let Some(t) = total(total_mb) {
                // SAFETY: оба дескриптора открыты.
                nested = unsafe { AssignProcessToJobObject(t.0, proc) } != 0;
            }
        }
        let job = create().ok_or_else(|| format!("CreateJobObject: {}", std::io::Error::last_os_error()))?;
        if !set_limits(job.0, cap_mb, true) {
            return Err(format!("SetInformationJobObject: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: оба дескриптора открыты.
        if unsafe { AssignProcessToJobObject(job.0, proc) } == 0 {
            return Err(format!("AssignProcessToJobObject: {}", std::io::Error::last_os_error()));
        }
        for d in descendants(pid) {
            // SAFETY: дескриптор потомка открывается и закрывается здесь же; неудача — просто пропуск.
            unsafe {
                let h = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, d);
                if !h.is_null() {
                    if nested {
                        if let Some(t) = total(total_mb) {
                            AssignProcessToJobObject(t.0, h);
                        }
                    }
                    AssignProcessToJobObject(job.0, h);
                    CloseHandle(h);
                }
            }
        }
        if total_mb > 0 && !nested {
            tracing::debug!("общий job агентов недоступен: предел только на агента");
        }
        Ok(job)
    })();
    // SAFETY: открыт выше.
    unsafe { CloseHandle(proc) };
    res
}

/// Потомки `root`, запущенные до того, как он попал в job.
fn descendants(root: u32) -> Vec<u32> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    let mut pairs = Vec::new();
    // SAFETY: снимок процессов, dwSize выставлен, дескриптор закрывается.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return vec![];
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            pairs.push((e.th32ProcessID, e.th32ParentProcessID));
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    let mut out = vec![root];
    let mut i = 0;
    while i < out.len() {
        let p = out[i];
        out.extend(pairs.iter().filter(|(c, pp)| *pp == p && *c != p && !out.contains(c)).map(|(c, _)| *c).collect::<Vec<_>>());
        i += 1;
    }
    out.remove(0);
    out
}

/// Память машины, МиБ.
pub fn total_ram_mb() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: dwLength выставлен, как требует API.
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut m) != 0).then_some(m.ullTotalPhys / (1024 * 1024))
    }
}
