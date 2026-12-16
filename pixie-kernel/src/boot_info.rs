use spin::Mutex;
use uefi::boot::{self, OpenProtocolAttributes, OpenProtocolParams, SearchType};
use uefi::mem::memory_map::{MemoryMapOwned, MemoryType};
use uefi::proto::console::gop::{GraphicsOutput, PixelFormat};
use uefi::proto::device_path::{DevicePath, DeviceSubType, DeviceType};
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::network::snp::{NetworkState, SimpleNetwork};
use uefi::table::cfg::ConfigTableEntry;
use uefi::{Handle, Identify};

pub const MAX_FRAMEBUFFERS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FbPixelFormat {
    Bgr,
    Rgb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramebufferInfo {
    pub base: u64,
    pub size: usize,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub pixel_format: FbPixelFormat,
}

impl FramebufferInfo {
    pub const fn empty() -> Self {
        Self {
            base: 0,
            size: 0,
            width: 0,
            height: 0,
            stride: 0,
            pixel_format: FbPixelFormat::Bgr,
        }
    }

    pub const fn is_valid(&self) -> bool {
        self.base != 0
            && self.size > 0
            && self.width > 0
            && self.height > 0
            && self.stride >= self.width
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BootInfo {
    pub framebuffers: [FramebufferInfo; MAX_FRAMEBUFFERS],
    pub fb_count: usize,
    pub gop_handles_seen: usize,
    pub rsdp_addr: Option<u64>,
    pub uefi_mac: Option<[u8; 6]>,
}

impl BootInfo {
    pub fn framebuffers(&self) -> &[FramebufferInfo] {
        &self.framebuffers[..self.fb_count.min(MAX_FRAMEBUFFERS)]
    }

    pub fn logical_resolution(&self) -> (u32, u32) {
        let mut min_w = u32::MAX;
        let mut min_h = u32::MAX;
        for fb in self.framebuffers() {
            if fb.is_valid() {
                min_w = min_w.min(fb.width);
                min_h = min_h.min(fb.height);
            }
        }
        if min_w == u32::MAX || min_h == u32::MAX {
            (800, 600)
        } else {
            (min_w, min_h)
        }
    }
}

pub static BOOT_INFO: Mutex<Option<BootInfo>> = Mutex::new(None);

pub(crate) fn is_valid_mac(mac: &[u8]) -> bool {
    mac.len() == 6 && mac.iter().any(|&b| b != 0) && mac != [0xFF; 6]
}

fn snp_handle_mac(handle: Handle) -> Option<[u8; 6]> {
    let snp = unsafe {
        boot::open_protocol::<SimpleNetwork>(
            OpenProtocolParams {
                handle,
                agent: boot::image_handle(),
                controller: None,
            },
            OpenProtocolAttributes::GetProtocol,
        )
    }
    .ok()?;
    let mode = snp.mode();
    let cur = &mode.current_address.0[..6];
    let perm = &mode.permanent_address.0[..6];
    let slice = if is_valid_mac(cur) {
        cur
    } else if is_valid_mac(perm) {
        perm
    } else {
        return None;
    };
    let mut mac = [0u8; 6];
    mac.copy_from_slice(slice);
    Some(mac)
}

fn loaded_image_boot_mac() -> Option<[u8; 6]> {
    let li = unsafe {
        boot::open_protocol::<LoadedImage>(
            OpenProtocolParams {
                handle: boot::image_handle(),
                agent: boot::image_handle(),
                controller: None,
            },
            OpenProtocolAttributes::GetProtocol,
        )
    }
    .ok()?;
    let dev_handle = li.device()?;
    if let Ok(dp) = unsafe {
        boot::open_protocol::<DevicePath>(
            OpenProtocolParams {
                handle: dev_handle,
                agent: boot::image_handle(),
                controller: None,
            },
            OpenProtocolAttributes::GetProtocol,
        )
    } {
        for node in dp.node_iter() {
            if node.full_type() == (DeviceType::MESSAGING, DeviceSubType::MESSAGING_MAC_ADDRESS)
                && node.data().len() >= 6
                && is_valid_mac(&node.data()[..6])
            {
                let mut mac = [0u8; 6];
                mac.copy_from_slice(&node.data()[..6]);
                return Some(mac);
            }
        }
    }
    snp_handle_mac(dev_handle)
}

pub fn collect_and_exit_boot_services() -> (BootInfo, MemoryMapOwned) {
    // 1. Disable UEFI watchdog timer and calibrate TSC timer
    let _ = boot::set_watchdog_timer(0, 0x10000, None);
    crate::timer::Timer::ensure_init();

    // 2. Cache UEFI BootCurrent / BootOrder / BootXXXX before exiting boot services
    crate::boot_options::BootOptions::init_pre_ebs();

    // Identify the NIC handle / MAC that actually loaded pixie-client.efi so dual-NIC
    // systems with multiple active SNP handles don't arbitrarily pick handle 0.
    let boot_mac =
        loaded_image_boot_mac().or_else(crate::boot_options::BootOptions::current_boot_mac);

    // 3. Stop UEFI SimpleNetwork (SNP / UNDI) on all handles and capture best active MAC
    let mut best_mac: Option<(u8, [u8; 6])> = None;
    if let Ok(handles) = boot::locate_handle_buffer(SearchType::ByProtocol(&SimpleNetwork::GUID)) {
        for &handle in handles.iter() {
            if let Ok(snp) = unsafe {
                boot::open_protocol::<SimpleNetwork>(
                    OpenProtocolParams {
                        handle,
                        agent: boot::image_handle(),
                        controller: None,
                    },
                    OpenProtocolAttributes::GetProtocol,
                )
            } {
                let mode = snp.mode();
                let cur_mac = &mode.current_address.0[..6];
                let perm_mac = &mode.permanent_address.0[..6];
                let chosen = if is_valid_mac(cur_mac) {
                    Some((cur_mac, true))
                } else if is_valid_mac(perm_mac) {
                    Some((perm_mac, false))
                } else {
                    None
                };

                if let Some((mac_slice, has_current)) = chosen {
                    let mut score = 0u8;
                    if boot_mac.is_some_and(|bm| bm == mac_slice) {
                        score += 16;
                    }
                    if mode.state == NetworkState::INITIALIZED {
                        score += 4;
                    }
                    if !bool::from(mode.media_present_supported) || bool::from(mode.media_present) {
                        score += 2;
                    }
                    if has_current {
                        score += 1;
                    }
                    if best_mac.is_none_or(|(best_score, _)| score > best_score) {
                        let mut m = [0u8; 6];
                        m.copy_from_slice(mac_slice);
                        best_mac = Some((score, m));
                    }
                }

                let _ = snp.receive_filters(
                    uefi::proto::network::snp::ReceiveFlags::empty(),
                    uefi::proto::network::snp::ReceiveFlags::empty(),
                    false,
                    None,
                );
                let _ = snp.shutdown();
                let _ = snp.stop();
            }
        }
    }
    let uefi_mac = best_mac.map(|(_, m)| m).or(boot_mac);

    // 4. Locate all GOP Framebuffers (multi-screen replication)
    let mut framebuffers = [FramebufferInfo::empty(); MAX_FRAMEBUFFERS];
    let mut fb_count = 0usize;
    let mut gop_handles_seen = 0usize;

    if let Ok(handles) = boot::locate_handle_buffer(SearchType::ByProtocol(&GraphicsOutput::GUID)) {
        gop_handles_seen = handles.len();
        for &handle in handles.iter() {
            let Ok(mut gop) = (unsafe {
                boot::open_protocol::<GraphicsOutput>(
                    OpenProtocolParams {
                        handle,
                        agent: boot::image_handle(),
                        controller: None,
                    },
                    OpenProtocolAttributes::GetProtocol,
                )
            }) else {
                continue;
            };

            let best_mode = gop
                .modes()
                .filter(|m| matches!(m.info().pixel_format(), PixelFormat::Bgr | PixelFormat::Rgb))
                .max_by_key(|m| {
                    let (w, h) = m.info().resolution();
                    let pref = if w <= 1920 && h <= 1080 {
                        1_000_000_000
                    } else {
                        0
                    };
                    pref + (w * h)
                });
            if let Some(mode) = best_mode {
                let cur = gop.current_mode_info();
                if mode.info().resolution() != cur.resolution()
                    || mode.info().pixel_format() != cur.pixel_format()
                {
                    let _ = gop.set_mode(&mode);
                }
            }

            let info = gop.current_mode_info();
            let fmt = match info.pixel_format() {
                PixelFormat::Rgb => FbPixelFormat::Rgb,
                PixelFormat::Bgr => FbPixelFormat::Bgr,
                _ => continue,
            };
            let (w, h) = info.resolution();
            let stride = info.stride();
            let mut fb = gop.frame_buffer();
            let fb_info = FramebufferInfo {
                base: fb.as_mut_ptr() as u64,
                size: fb.size(),
                width: w as u32,
                height: h as u32,
                stride: stride as u32,
                pixel_format: fmt,
            };
            if !fb_info.is_valid() {
                continue;
            }
            if let Some(existing) = framebuffers[..fb_count]
                .iter_mut()
                .find(|existing| existing.base == fb_info.base)
            {
                existing.size = existing.size.max(fb_info.size);
                continue;
            }
            if fb_count < MAX_FRAMEBUFFERS {
                framebuffers[fb_count] = fb_info;
                fb_count += 1;
            }
        }
    }

    // 5. Find ACPI RSDP physical address from UEFI Configuration Table
    let rsdp_addr = uefi::system::with_config_table(|entries| {
        entries
            .iter()
            .find(|e| e.guid == ConfigTableEntry::ACPI2_GUID)
            .or_else(|| {
                entries
                    .iter()
                    .find(|e| e.guid == ConfigTableEntry::ACPI_GUID)
            })
            .map(|e| e.address as u64)
    });

    // 6. Exit UEFI Boot Services
    let memory_map = unsafe { boot::exit_boot_services(Some(MemoryType::LOADER_DATA)) };

    let info = BootInfo {
        framebuffers,
        fb_count,
        gop_handles_seen,
        rsdp_addr,
        uefi_mac,
    };
    *BOOT_INFO.lock() = Some(info);
    (info, memory_map)
}
