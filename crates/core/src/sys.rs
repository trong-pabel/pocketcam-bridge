//! Small Windows services: our own resource use and "start with Windows".
use std::time::Instant;

use windows::Win32::Foundation::{ERROR_SUCCESS, FILETIME};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::core::{HSTRING, PCWSTR, w};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("PocketCam Bridge");

pub struct Usage {
    last: Instant,
    last_cpu: u64,
    cores: f32,
}

#[allow(clippy::new_without_default)]
impl Usage {
    pub fn new() -> Self {
        Self { last: Instant::now(), last_cpu: cpu_100ns(), cores: std::thread::available_parallelism().map_or(1.0, |n| n.get() as f32) }
    }

    /// CPU as Task Manager counts it (percent of the whole PC) since the last call, and memory in MB.
    pub fn sample(&mut self) -> (f32, f32) {
        let (now, cpu) = (Instant::now(), cpu_100ns());
        let wall = now.duration_since(self.last).as_secs_f32().max(0.001);
        let pct = (cpu - self.last_cpu) as f32 / 1e7 / wall / self.cores * 100.0;
        (self.last, self.last_cpu) = (now, cpu);
        let mut m = PROCESS_MEMORY_COUNTERS::default();
        let _ = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m, size_of::<PROCESS_MEMORY_COUNTERS>() as u32) };
        (pct, m.WorkingSetSize as f32 / 1048576.0)
    }
}

fn cpu_100ns() -> u64 {
    let [mut c, mut e, mut k, mut u] = [FILETIME::default(); 4];
    let _ = unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) };
    let n = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    n(k) + n(u)
}

pub fn autostart() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    let rc = unsafe {
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let cmd = HSTRING::from(format!("\"{}\" --hidden", exe.display()));
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(cmd.as_ptr().cast()), (cmd.len() as u32 + 1) * 2)
        } else if autostart() {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME)
        } else {
            ERROR_SUCCESS
        }
    };
    if rc == ERROR_SUCCESS { Ok(()) } else { Err(windows::core::Error::from_hresult(rc.to_hresult()).message()) }
}
