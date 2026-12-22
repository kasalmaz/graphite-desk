use serde::Serialize;
use windows::core::PCWSTR;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eMultimedia, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::GetSystemTimes;

#[derive(Debug, Clone, Serialize)]
pub struct DiskSnapshot {
    pub mount: String,
    pub free_gb: f32,
    pub total_gb: f32,
    pub used_percent: u8,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SystemSnapshot {
    pub cpu_percent: u8,
    pub ram_percent: u8,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub uptime_minutes: u64,
    pub is_muted: bool,
    pub volume_percent: u8,
    pub disks: Vec<DiskSnapshot>,
    pub battery_percent: Option<u8>,
    pub battery_charging: bool,
}

pub struct TelemetryState {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    has_prev: bool,
    disk_tick_counter: u32,
    cached_disks: Vec<DiskSnapshot>,
    audio_endpoint: Option<IAudioEndpointVolume>,
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn get_audio_endpoint() -> Option<IAudioEndpointVolume> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .ok()?;
        device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
    }
}

fn query_disks() -> Vec<DiskSnapshot> {
    let mut out = Vec::new();
    for letter in ['C', 'D', 'E', 'F', 'G'] {
        let root = format!("{letter}:\\");
        if !std::path::Path::new(&root).exists() {
            continue;
        }
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let mut free_avail = 0u64;
        let mut total_bytes = 0u64;
        let mut total_free = 0u64;

        let ok = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free_avail),
                Some(&mut total_bytes),
                Some(&mut total_free),
            )
            .is_ok()
        };
        if ok && total_bytes > 0 {
            let gb = 1024.0 * 1024.0 * 1024.0;
            let free_gb = ((free_avail as f64 / gb) * 10.0).round() as f32 / 10.0;
            let total_gb = ((total_bytes as f64 / gb) * 10.0).round() as f32 / 10.0;
            let used_pct = (((total_bytes.saturating_sub(free_avail)) as f64 / total_bytes as f64) * 100.0)
                .round()
                .clamp(0.0, 100.0) as u8;
            out.push(DiskSnapshot {
                mount: format!("{letter}:"),
                free_gb,
                total_gb,
                used_percent: used_pct,
            });
        }
    }
    out
}

fn query_battery() -> (Option<u8>, bool) {
    let mut sps = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut sps) }.is_err() {
        return (None, false);
    }
    // 128 = No system battery
    if sps.BatteryFlag == 128 || sps.BatteryLifePercent > 100 {
        return (None, false);
    }
    let charging = sps.ACLineStatus == 1 || (sps.BatteryFlag & 8) != 0;
    (Some(sps.BatteryLifePercent), charging)
}

impl TelemetryState {
    pub fn new() -> Self {
        let mut s = Self {
            prev_idle: 0,
            prev_kernel: 0,
            prev_user: 0,
            has_prev: false,
            disk_tick_counter: 0,
            cached_disks: query_disks(),
            audio_endpoint: get_audio_endpoint(),
        };
        let _ = s.read_cpu();
        s
    }

    fn ensure_audio_endpoint(&mut self) -> Option<&IAudioEndpointVolume> {
        if self.audio_endpoint.is_none() {
            self.audio_endpoint = get_audio_endpoint();
        }
        self.audio_endpoint.as_ref()
    }

    fn read_audio_volume(&mut self) -> (bool, u8) {
        for _ in 0..2 {
            if let Some(ep) = self.ensure_audio_endpoint() {
                unsafe {
                    if let (Ok(muted), Ok(scalar)) = (ep.GetMute(), ep.GetMasterVolumeLevelScalar()) {
                        return (muted.as_bool(), (scalar * 100.0).round().clamp(0.0, 100.0) as u8);
                    }
                }
                self.audio_endpoint = None;
            } else {
                break;
            }
        }
        (false, 0)
    }

    fn read_cpu(&mut self) -> u8 {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();

        let ok = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_ok();
        if !ok {
            return 0;
        }

        let idle_v = ft_to_u64(idle);
        let kernel_v = ft_to_u64(kernel);
        let user_v = ft_to_u64(user);

        if !self.has_prev {
            self.prev_idle = idle_v;
            self.prev_kernel = kernel_v;
            self.prev_user = user_v;
            self.has_prev = true;
            return 0;
        }

        let d_idle = idle_v.saturating_sub(self.prev_idle);
        let d_kernel = kernel_v.saturating_sub(self.prev_kernel);
        let d_user = user_v.saturating_sub(self.prev_user);

        self.prev_idle = idle_v;
        self.prev_kernel = kernel_v;
        self.prev_user = user_v;

        let total = d_kernel.saturating_add(d_user);
        if total == 0 {
            return 0;
        }
        let busy = total.saturating_sub(d_idle);
        ((busy * 100) / total).min(100) as u8
    }

    pub fn snapshot(&mut self) -> SystemSnapshot {
        let cpu_percent = self.read_cpu();

        let mut mem = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        let (ram_percent, ram_used_gb, ram_total_gb) =
            if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() {
                let total = mem.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0);
                let avail = mem.ullAvailPhys as f64 / (1024.0 * 1024.0 * 1024.0);
                let used = (total - avail).max(0.0);
                (
                    mem.dwMemoryLoad.min(100) as u8,
                    (used * 10.0).round() as f32 / 10.0,
                    (total * 10.0).round() as f32 / 10.0,
                )
            } else {
                (0, 0.0, 0.0)
            };

        let uptime_minutes = unsafe { GetTickCount64() / 60_000 };

        let (is_muted, volume_percent) = self.read_audio_volume();

        self.disk_tick_counter = self.disk_tick_counter.wrapping_add(1);
        if self.disk_tick_counter % 15 == 0 {
            self.cached_disks = query_disks();
        }
        let (battery_percent, battery_charging) = query_battery();

        SystemSnapshot {
            cpu_percent,
            ram_percent,
            ram_used_gb,
            ram_total_gb,
            uptime_minutes,
            is_muted,
            volume_percent,
            disks: self.cached_disks.clone(),
            battery_percent,
            battery_charging,
        }
    }

    pub fn toggle_mute(&mut self) -> bool {
        for _ in 0..2 {
            if let Some(ep) = self.ensure_audio_endpoint() {
                unsafe {
                    if let Ok(current) = ep.GetMute() {
                        let next = !current.as_bool();
                        if ep.SetMute(next, std::ptr::null()).is_ok() {
                            return next;
                        }
                    }
                }
                self.audio_endpoint = None;
            } else {
                break;
            }
        }
        false
    }

    pub fn set_volume(&mut self, percent: u8) -> u8 {
        let clamped = percent.min(100);
        for _ in 0..2 {
            if let Some(ep) = self.ensure_audio_endpoint() {
                unsafe {
                    if ep
                        .SetMasterVolumeLevelScalar(clamped as f32 / 100.0, std::ptr::null())
                        .is_ok()
                    {
                        return clamped;
                    }
                }
                self.audio_endpoint = None;
            } else {
                break;
            }
        }
        clamped
    }
}
