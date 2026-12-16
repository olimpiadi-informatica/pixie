use core::sync::atomic::{Ordering, fence};

use crate::error::{Error, Result};
use crate::hal::Hal;
use crate::net::intel::{IntelRings, read_ral_rah_mac, write_mta_and_rar0};
use crate::net::{is_valid_mac, resolve_mac};
use crate::pci::PciDevice;

pub use crate::net::intel::{BUFFER_SIZE, NUM_RX_DESC, NUM_TX_DESC, RxDesc, TxDesc};

const REG_CTRL: u64 = 0x0000;
const REG_STATUS: u64 = 0x0008;
const REG_EERD: u64 = 0x0014;
const REG_CTRL_EXT: u64 = 0x0018;
const REG_ICR: u64 = 0x00C0;
const REG_IMC: u64 = 0x00D8;
const REG_RCTL: u64 = 0x0100;
const REG_TCTL: u64 = 0x0400;
const REG_TIPG: u64 = 0x0410;
const REG_EXTCNF_CTRL: u64 = 0x0F00;
const REG_IOSFPC: u64 = 0x0F28;
const REG_RDBAL: u64 = 0x2800;
const REG_RDBAH: u64 = 0x2804;
const REG_RDLEN: u64 = 0x2808;
const REG_RDH: u64 = 0x2810;
const REG_RDT: u64 = 0x2818;
const REG_RDTR: u64 = 0x2820;
const REG_RXDCTL: u64 = 0x2828;
const REG_RADV: u64 = 0x282C;
const REG_TDBAL: u64 = 0x3800;
const REG_TDBAH: u64 = 0x3804;
const REG_TDLEN: u64 = 0x3808;
const REG_TDH: u64 = 0x3810;
const REG_TDT: u64 = 0x3818;
const REG_TXDCTL: u64 = 0x3828;
const REG_TARC0: u64 = 0x3840;
const REG_CRCERRS: u64 = 0x4000;
const REG_MPC: u64 = 0x4010;
const REG_GPRC: u64 = 0x4074;
const REG_GPTC: u64 = 0x4080;
const REG_RNBC: u64 = 0x40A0;
const REG_RXCSUM: u64 = 0x5000;
const REG_RFCTL: u64 = 0x5008;
const REG_MTA: u64 = 0x5200;
const REG_RAL: u64 = 0x5400;
const REG_RAH: u64 = 0x5404;
const REG_MRQC: u64 = 0x5818;
const REG_MANC: u64 = 0x5820;
const REG_MANC2H: u64 = 0x5860;
const REG_FWSM: u64 = 0x5B54;
const REG_FEXTNVM11: u64 = 0x5BBC;
const REG_FFLT_DBG: u64 = 0x5F04;

const CTRL_LRST: u32 = 1 << 3;
const CTRL_ASDE: u32 = 1 << 5;
const CTRL_SLU: u32 = 1 << 6;
const CTRL_FRCSPD: u32 = 1 << 11;
const CTRL_FRCDPLX: u32 = 1 << 12;
const CTRL_RST: u32 = 1 << 26;
const CTRL_VME: u32 = 1 << 30;
const CTRL_PHY_RST: u32 = 1 << 31;

const CTRL_EXT_RO_DIS: u32 = 1 << 22;
const CTRL_EXT_DRV_LOAD: u32 = 1 << 28;

const RFCTL_EXSTEN: u32 = 1 << 15;
const MANC_EN_MNG2HOST: u32 = 1 << 21;
const MANC_ARP_EN: u32 = 1 << 13;
const FWSM_PCIM2PCI: u32 = 1 << 24;
const FEXTNVM11_DISABLE_MULR_FIX: u32 = 1 << 13;
const FFLT_DBG_DONT_GATE_WAKE_DMA_CLK: u32 = 1 << 12;
const IOSFPC_RDMTS_HEX: u32 = 1 << 16;

const RCTL_EN: u32 = 1 << 1;
const RCTL_UPE: u32 = 1 << 3;
const RCTL_MPE: u32 = 1 << 4;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_SZ_2048: u32 = 0 << 16;
const RCTL_SECRC: u32 = 1 << 26;

const RXDCTL_ENABLE: u32 = 1 << 25;

const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;
const TCTL_CT_SHIFT: u32 = 4;
const TCTL_COLD_SHIFT: u32 = 12;
const TCTL_RTLC: u32 = 1 << 24;
const TCTL_MULR: u32 = 1 << 28;

const TXDCTL_PTHRESH_31: u32 = 0x1F;
const TXDCTL_HTHRESH_1: u32 = 1 << 8;
const TXDCTL_WTHRESH_1: u32 = 1 << 16;
const TXDCTL_COUNT_DESC: u32 = 1 << 22;
const TXDCTL_GRAN: u32 = 1 << 24;
const TXDCTL_ENABLE: u32 = 1 << 25;
const TXDCTL_DMA_BURST: u32 =
    TXDCTL_PTHRESH_31 | TXDCTL_HTHRESH_1 | TXDCTL_WTHRESH_1 | TXDCTL_COUNT_DESC | TXDCTL_GRAN;
const TXDCTL_ICH_WB: u32 = TXDCTL_PTHRESH_31 | TXDCTL_WTHRESH_1 | TXDCTL_COUNT_DESC | TXDCTL_GRAN;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct E1000Stats {
    pub gprc: u32,
    pub gptc: u32,
    pub mpc: u32,
    pub rnbc: u32,
    pub crcerrs: u32,
    pub rdh: u32,
    pub rdt: u32,
    pub tdh: u32,
    pub tdt: u32,
    pub status: u32,
    pub tctl: u32,
    pub txdctl: u32,
    pub rctl: u32,
    pub rxdctl: u32,
}

pub struct E1000Device<H: Hal> {
    pub pci: PciDevice,
    pub mmio_base: u64,
    pub hal: H,
    mac: [u8; 6],
    rings: IntelRings,
}

fn delay_us<H: Hal>(hal: &H, us: i64) {
    let start = hal.micros();
    let mut last = start;
    let mut stalled = 0usize;
    loop {
        let now = hal.micros();
        if now.saturating_sub(start) >= us {
            break;
        }
        if now == last {
            stalled += 1;
            if stalled >= 50_000 {
                break;
            }
        } else {
            last = now;
            stalled = 0;
        }
        core::hint::spin_loop();
    }
}

fn is_i219(device_id: u16) -> bool {
    matches!(
        device_id,
        0x0D4C..=0x0D4F
            | 0x0D53
            | 0x0D55
            | 0x0DC5..=0x0DC8
            | 0x156F..=0x1570
            | 0x15B7..=0x15B9
            | 0x15BB..=0x15BE
            | 0x15D6..=0x15D8
            | 0x15E3
            | 0x15F4
            | 0x15F9..=0x15FC
            | 0x1A1C..=0x1A1F
            | 0x550A..=0x550F
            | 0x57A0..=0x57A1
    )
}

fn wait_reg_clear<H: Hal>(hal: &H, base: u64, reg: u64, mask: u32, timeout_us: i64) -> bool {
    let start = hal.micros();
    let mut last = start;
    let mut stalled = 0usize;
    loop {
        let v = hal.mmio_read32(base + reg);
        if v == 0xFFFF_FFFF || (v & mask) == 0 {
            return true;
        }
        let now = hal.micros();
        if now.saturating_sub(start) >= timeout_us {
            return false;
        }
        if now == last {
            stalled += 1;
            if stalled >= 20_000 {
                return false;
            }
        } else {
            last = now;
            stalled = 0;
        }
        core::hint::spin_loop();
    }
}

impl<H: Hal> E1000Device<H> {
    fn mmio_read(&self, offset: u64) -> u32 {
        self.hal.mmio_read32(self.mmio_base + offset)
    }

    fn mmio_write(&self, offset: u64, val: u32) {
        self.hal.mmio_write32(self.mmio_base + offset, val);
    }

    fn safe_write_tail(hal: &H, base: u64, reg: u64, val: u32) {
        for _ in 0..2000 {
            let fwsm = hal.mmio_read32(base + REG_FWSM);
            if fwsm == 0xFFFF_FFFF || (fwsm & FWSM_PCIM2PCI) == 0 {
                break;
            }
        }
        hal.mmio_write32(base + reg, val);
        for _ in 0..1000 {
            if hal.mmio_read32(base + reg) == val {
                return;
            }
            hal.mmio_write32(base + reg, val);
        }
    }

    fn read_eeprom(hal: &H, base: u64, addr: u8) -> u16 {
        let poll_eerd = |done_bit: u32| -> Option<u16> {
            let start = hal.micros();
            let mut last = start;
            let mut stalled = 0usize;
            loop {
                let val = hal.mmio_read32(base + REG_EERD);
                if val == 0xFFFF_FFFF {
                    return None;
                }
                if (val & done_bit) != 0 {
                    return Some((val >> 16) as u16);
                }
                let now = hal.micros();
                if now.saturating_sub(start) >= 10_000 {
                    return None;
                }
                if now == last {
                    stalled += 1;
                    if stalled >= 5_000 {
                        return None;
                    }
                } else {
                    last = now;
                    stalled = 0;
                }
                core::hint::spin_loop();
            }
        };

        // e1000 format: start=bit 0, addr=bits 8..15, done=bit 4, data=bits 16..31
        hal.mmio_write32(base + REG_EERD, 1 | ((addr as u32) << 8));
        if let Some(word) = poll_eerd(1 << 4) {
            return word;
        }

        // e1000e format: start=bit 0, addr=bits 2..15, done=bit 1, data=bits 16..31
        hal.mmio_write32(base + REG_EERD, 1 | ((addr as u32) << 2));
        poll_eerd(1 << 1).unwrap_or(0)
    }

    /// Initializes an Intel e1000 / e1000e (82540EM, 82574L, I217, I218, I219) Ethernet controller:
    /// - Reads MAC from RAL/RAH, falling back to EEPROM (`EERD`), `fallback_mac`, or locally-administered default.
    /// - Disables interrupts (`IMC = 0xFFFF_FFFF`). On I219 (PCH-SPT through PCH-ADP), performs a safe
    ///   MAC-only `CTRL.RST` (with `FEXTNVM11.DISABLE_MULR_FIX`, `SWFLAG`, 25ms no-MMIO wait, and no `PHY_RST`);
    ///   on older models, stops RX/TX cleanly without asserting `CTRL.RST`.
    /// - Clears `RFCTL` (`0x5008`, disabling `EXSTEN`) and `MRQC` (`0x5818`, disabling multi-queue RSS).
    /// - Configures `FEXTNVM11`, `FFLT_DBG`, `IOSFPC`, `TARC0`/`TARC1`, and `MANC` per Linux `e1000e`.
    /// - Initializes RX ring (`RCTL=0`, `RDTR=0`, `RADV=0`, `RXCSUM=0`, `RDBAL/H`, `RDLEN`, `RDH=0`, `RDT=0`,
    ///   preserving default `RXDCTL` on I219 and configuring thresholds on older parts, enabling `RCTL`, then `RDT`).
    /// - Initializes TX Queue 0 (preserving `TCTL.MULR` and using `TXDCTL = 0x0141001F` on both queues on I219)
    ///   and leaves TX Queue 1 arbitration disabled in `TARC1`.
    pub fn new(
        pci: PciDevice,
        mmio_base: u64,
        fallback_mac: Option<[u8; 6]>,
        hal: H,
    ) -> Result<Self> {
        if mmio_base == 0 {
            return Err(Error::msg("E1000 MMIO base is 0"));
        }
        pci.enable_bus_mastering(&hal);
        hal.map_mmio(mmio_base, 0x20000);

        if hal.mmio_read32(mmio_base + REG_STATUS) == 0xFFFF_FFFF {
            return Err(Error::msg("E1000 MMIO read returned 0xFFFFFFFF"));
        }

        // Release PCH EXTCNF_CTRL SWFLAG semaphore if held
        let extcnf = hal.mmio_read32(mmio_base + REG_EXTCNF_CTRL);
        if extcnf != 0xFFFF_FFFF && (extcnf & (1 << 5)) != 0 {
            hal.mmio_write32(mmio_base + REG_EXTCNF_CTRL, extcnf & !(1 << 5));
        }

        // 1. Read MAC address from RAL/RAH, falling back to EEPROM (EERD) and then fallback_mac
        let mut hw_mac = read_ral_rah_mac(&hal, mmio_base, REG_RAL, REG_RAH);
        if !is_valid_mac(&hw_mac) {
            let mut eeprom_mac = [0u8; 6];
            for i in 0..3 {
                let word = Self::read_eeprom(&hal, mmio_base, i as u8);
                eeprom_mac[i * 2] = (word & 0xFF) as u8;
                eeprom_mac[i * 2 + 1] = ((word >> 8) & 0xFF) as u8;
            }
            if is_valid_mac(&eeprom_mac) {
                hw_mac = eeprom_mac;
            }
        }
        let mac = resolve_mac(hw_mac, fallback_mac);

        // 2. Disable interrupts
        hal.mmio_write32(mmio_base + REG_IMC, 0xFFFF_FFFF);
        let _ = hal.mmio_read32(mmio_base + REG_ICR);

        let tctl_init = hal.mmio_read32(mmio_base + REG_TCTL);
        let tipg_init = hal.mmio_read32(mmio_base + REG_TIPG);
        let i219 = is_i219(pci.device_id);

        if i219 {
            // I219 (PCH-SPT through PCH-ADP) retains stale prefetched RX descriptors from
            // UEFI UNDI in its internal FIFO across RCTL=0, which permanently desynchronizes
            // RxDesc writebacks from rx_bufs unless a MAC-only CTRL.RST (without PHY_RST)
            // is issued. Follow iPXE intel.c + Linux ich8lan.c: set FEXTNVM11.DISABLE_MULR_FIX
            // before reset, stop RX/TX, acquire SWFLAG, pulse CTRL.RST without PHY_RST, and
            // wait 20ms with zero MMIO reads.
            let fextnvm11 = hal.mmio_read32(mmio_base + REG_FEXTNVM11);
            if fextnvm11 != 0xFFFF_FFFF {
                hal.mmio_write32(
                    mmio_base + REG_FEXTNVM11,
                    fextnvm11 | FEXTNVM11_DISABLE_MULR_FIX,
                );
            }
            hal.mmio_write32(mmio_base + REG_RCTL, 0);
            hal.mmio_write32(mmio_base + REG_TCTL, TCTL_PSP);
            let _ = hal.mmio_read32(mmio_base + REG_STATUS);
            delay_us(&hal, 10_000);

            // Best-effort acquire EXTCNF_CTRL.SWFLAG (bit 5) before MAC reset.
            let ext = hal.mmio_read32(mmio_base + REG_EXTCNF_CTRL);
            if ext != 0xFFFF_FFFF {
                hal.mmio_write32(mmio_base + REG_EXTCNF_CTRL, ext | (1 << 5));
                delay_us(&hal, 2_000);
            }

            let orig_ctrl = hal.mmio_read32(mmio_base + REG_CTRL);
            if orig_ctrl != 0xFFFF_FFFF {
                hal.mmio_write32(mmio_base + REG_CTRL, (orig_ctrl & !CTRL_PHY_RST) | CTRL_RST);
                // Do NOT touch MMIO for 20ms after CTRL.RST on I219 (hardware erratum).
                delay_us(&hal, 25_000);

                let new_ctrl = (orig_ctrl
                    & !(CTRL_RST
                        | CTRL_PHY_RST
                        | CTRL_LRST
                        | CTRL_FRCSPD
                        | CTRL_FRCDPLX
                        | CTRL_VME))
                    | CTRL_SLU
                    | CTRL_ASDE;
                hal.mmio_write32(mmio_base + REG_CTRL, new_ctrl);
                delay_us(&hal, 20_000);
            }

            let ext = hal.mmio_read32(mmio_base + REG_EXTCNF_CTRL);
            if ext != 0xFFFF_FFFF && (ext & (1 << 5)) != 0 {
                hal.mmio_write32(mmio_base + REG_EXTCNF_CTRL, ext & !(1 << 5));
            }

            hal.mmio_write32(mmio_base + REG_IMC, 0xFFFF_FFFF);
            let _ = hal.mmio_read32(mmio_base + REG_ICR);

            let ctrl_ext = hal.mmio_read32(mmio_base + REG_CTRL_EXT);
            if ctrl_ext != 0xFFFF_FFFF {
                hal.mmio_write32(
                    mmio_base + REG_CTRL_EXT,
                    ctrl_ext | CTRL_EXT_RO_DIS | CTRL_EXT_DRV_LOAD,
                );
            }
        } else {
            // 3. Stop RX and TX queues cleanly without asserting destructive CTRL.RST
            hal.mmio_write32(mmio_base + REG_RCTL, 0);
            hal.mmio_write32(mmio_base + REG_TCTL, 0);
            hal.mmio_write32(mmio_base + REG_RXDCTL, 0);
            hal.mmio_write32(mmio_base + REG_RXDCTL + 0x100, 0);
            hal.mmio_write32(mmio_base + REG_TXDCTL, 0);
            hal.mmio_write32(mmio_base + REG_TXDCTL + 0x100, 0);
            let _ = wait_reg_clear(&hal, mmio_base, REG_RXDCTL, RXDCTL_ENABLE, 20_000);
            let _ = wait_reg_clear(&hal, mmio_base, REG_TXDCTL, TXDCTL_ENABLE, 20_000);

            for q_off in [0u64, 0x100u64] {
                hal.mmio_write32(mmio_base + REG_RDBAH + q_off, 0);
                hal.mmio_write32(mmio_base + REG_RDBAL + q_off, 0);
                hal.mmio_write32(mmio_base + REG_RDLEN + q_off, 0);
                hal.mmio_write32(mmio_base + REG_RDH + q_off, 0);
                Self::safe_write_tail(&hal, mmio_base, REG_RDT + q_off, 0);

                hal.mmio_write32(mmio_base + REG_TDBAH + q_off, 0);
                hal.mmio_write32(mmio_base + REG_TDBAL + q_off, 0);
                hal.mmio_write32(mmio_base + REG_TDLEN + q_off, 0);
                hal.mmio_write32(mmio_base + REG_TDH + q_off, 0);
                Self::safe_write_tail(&hal, mmio_base, REG_TDT + q_off, 0);
            }

            hal.mmio_write32(mmio_base + REG_IMC, 0xFFFF_FFFF);
            let _ = hal.mmio_read32(mmio_base + REG_ICR);
        }

        // 4. Clear RFCTL (disabling EXSTEN) and MRQC (disabling multi-queue RSS)
        let rfctl = hal.mmio_read32(mmio_base + REG_RFCTL);
        let new_rfctl = if rfctl == 0xFFFF_FFFF {
            0
        } else {
            rfctl & !RFCTL_EXSTEN
        };
        hal.mmio_write32(mmio_base + REG_RFCTL, new_rfctl);
        hal.mmio_write32(mmio_base + REG_MRQC, 0);

        let tctl = if tctl_init != 0 && tctl_init != 0xFFFF_FFFF {
            // Preserve TCTL.MULR on I219/PCH (clearing MULR after UEFI UNDI stalls TX DMA).
            if i219 {
                tctl_init | TCTL_EN | TCTL_PSP | TCTL_RTLC
            } else {
                (tctl_init & !TCTL_MULR) | TCTL_EN | TCTL_PSP | TCTL_RTLC
            }
        } else {
            TCTL_EN | TCTL_PSP | TCTL_RTLC | (0x0F << TCTL_CT_SHIFT) | (0x40 << TCTL_COLD_SHIFT)
        };

        // 5. Configure FEXTNVM11, FFLT_DBG, IOSFPC, TARC0/TARC1, and MANC per Linux e1000e ich8lan/netdev.c
        let fextnvm11 = hal.mmio_read32(mmio_base + REG_FEXTNVM11);
        if fextnvm11 != 0xFFFF_FFFF {
            // On I219 (PCH-SPT+), set FEXTNVM11.DISABLE_MULR_FIX (bit 13) matching Linux e1000e & iPXE.
            let new_fext11 = if i219 {
                fextnvm11 | FEXTNVM11_DISABLE_MULR_FIX
            } else {
                fextnvm11 & !FEXTNVM11_DISABLE_MULR_FIX
            };
            hal.mmio_write32(mmio_base + REG_FEXTNVM11, new_fext11);
        }
        let fflt_dbg = hal.mmio_read32(mmio_base + REG_FFLT_DBG);
        if fflt_dbg != 0xFFFF_FFFF {
            hal.mmio_write32(
                mmio_base + REG_FFLT_DBG,
                fflt_dbg | FFLT_DBG_DONT_GATE_WAKE_DMA_CLK,
            );
        }
        let iosfpc = hal.mmio_read32(mmio_base + REG_IOSFPC);
        if iosfpc != 0xFFFF_FFFF {
            hal.mmio_write32(mmio_base + REG_IOSFPC, iosfpc | IOSFPC_RDMTS_HEX);
        }
        let tarc0 = hal.mmio_read32(mmio_base + REG_TARC0);
        if tarc0 != 0xFFFF_FFFF {
            // ich8lan: set required HW bits (23, 24, 26, 27) and SPT+ 2-req errata (bit 29, clear bit 28).
            // Never copy TARC0 (with ENABLE bit 10) into TARC1 while TX Queue 1 is disabled!
            let tarc0_val =
                (tarc0 & 0xCFFF_FFFF) | 0x2000_0000 | (1 << 23) | (1 << 24) | (1 << 26) | (1 << 27);
            hal.mmio_write32(mmio_base + REG_TARC0, tarc0_val);
        }
        let tarc1 = hal.mmio_read32(mmio_base + REG_TARC0 + 0x100);
        if tarc1 != 0xFFFF_FFFF {
            // ich8lan: keep TX queue 1 disabled (clear bit 10), set bits 24, 26, 30, and set bit 28
            // iff TCTL.MULR is 0 (clear bit 28 when TCTL.MULR is 1).
            let mut tarc1_val = (tarc1 & !(1 << 10)) | (1 << 24) | (1 << 26) | (1 << 30);
            if (tctl & TCTL_MULR) != 0 {
                tarc1_val &= !(1 << 28);
            } else {
                tarc1_val |= 1 << 28;
            }
            hal.mmio_write32(mmio_base + REG_TARC0 + 0x100, tarc1_val);
        }
        let manc = hal.mmio_read32(mmio_base + REG_MANC);
        if manc != 0xFFFF_FFFF {
            let new_manc = (manc | MANC_EN_MNG2HOST) & !MANC_ARP_EN;
            hal.mmio_write32(mmio_base + REG_MANC, new_manc);
            hal.mmio_write32(mmio_base + REG_MANC2H, 0xFFFF_FFFF);
        }

        // 6. Force link up in CTRL without asserting CTRL_RST or preserving VME/PHY_RST
        let ctrl = hal.mmio_read32(mmio_base + REG_CTRL);
        let ctrl_base = if ctrl == 0xFFFF_FFFF { 0 } else { ctrl };
        hal.mmio_write32(
            mmio_base + REG_CTRL,
            (ctrl_base & !(CTRL_RST | CTRL_VME | CTRL_PHY_RST)) | CTRL_SLU,
        );

        // 7. Clear Multicast Table Array (MTA) and program RAL0/RAH0
        write_mta_and_rar0(&hal, mmio_base, REG_MTA, REG_RAL, REG_RAH, mac);

        // 8. Allocate DMA memory for RX and TX rings + buffers
        let mut rings = IntelRings::alloc(&hal, "Out of DMA memory for e1000")?;

        // 9. Initialize RX ring in strict order
        hal.mmio_write32(mmio_base + REG_RCTL, 0);
        hal.mmio_write32(mmio_base + REG_RDTR, 0);
        hal.mmio_write32(mmio_base + REG_RADV, 0);
        hal.mmio_write32(mmio_base + REG_RXCSUM, 0);
        hal.mmio_write32(mmio_base + REG_RDBAH, (rings.rx_ring.phys >> 32) as u32);
        hal.mmio_write32(mmio_base + REG_RDBAL, rings.rx_ring.phys as u32);
        hal.mmio_write32(mmio_base + REG_RDLEN, IntelRings::RX_RING_BYTES as u32);
        hal.mmio_write32(mmio_base + REG_RDH, 0);
        let hw_rdh = hal.mmio_read32(mmio_base + REG_RDH);
        let rx_start = if (hw_rdh as usize) < NUM_RX_DESC {
            hw_rdh as usize
        } else {
            0
        };
        rings.rx_cur = rx_start;
        hal.mmio_write32(mmio_base + REG_RDT, rx_start as u32);

        if !i219 {
            let rxdctl_orig = hal.mmio_read32(mmio_base + REG_RXDCTL);
            let rxdctl_base = if rxdctl_orig == 0xFFFF_FFFF {
                0
            } else {
                rxdctl_orig & !(0x3F | (0x3F << 8) | (0x3F << 16))
            };
            let rxdctl = rxdctl_base | 16 | (4 << 8) | (1 << 16) | RXDCTL_ENABLE;
            hal.mmio_write32(mmio_base + REG_RXDCTL, rxdctl);
            hal.mmio_write32(mmio_base + REG_RXDCTL + 0x100, 0);

            for _ in 0..1_000 {
                if (hal.mmio_read32(mmio_base + REG_RXDCTL) & RXDCTL_ENABLE) != 0 {
                    break;
                }
            }
        }

        let rctl = RCTL_EN | RCTL_UPE | RCTL_MPE | RCTL_BAM | RCTL_SZ_2048 | RCTL_SECRC;
        hal.mmio_write32(mmio_base + REG_RCTL, rctl);
        fence(Ordering::SeqCst);
        let rdt_init = (rx_start + NUM_RX_DESC - 1) % NUM_RX_DESC;
        Self::safe_write_tail(&hal, mmio_base, REG_RDT, rdt_init as u32);

        // 10. Initialize TX Queue 0 ring (syncing TDT to TDH BEFORE enabling TXDCTL/TCTL)
        hal.mmio_write32(mmio_base + REG_TDBAH, (rings.tx_ring.phys >> 32) as u32);
        hal.mmio_write32(mmio_base + REG_TDBAL, rings.tx_ring.phys as u32);
        hal.mmio_write32(mmio_base + REG_TDLEN, IntelRings::TX_RING_BYTES as u32);
        hal.mmio_write32(mmio_base + REG_TDH, 0);
        let pre_tdh = rings.sync_hw_tdh(hal.mmio_read32(mmio_base + REG_TDH));
        hal.mmio_write32(mmio_base + REG_TDT, pre_tdh as u32);

        let tipg_val = if tipg_init != 0 && tipg_init != 0xFFFF_FFFF {
            tipg_init
        } else {
            10 | (8 << 10) | (6 << 20)
        };
        hal.mmio_write32(mmio_base + REG_TIPG, tipg_val);

        let txdctl_orig = hal.mmio_read32(mmio_base + REG_TXDCTL);
        let txdctl_base = if txdctl_orig == 0xFFFF_FFFF {
            0
        } else {
            txdctl_orig & !(0x3F | (0x3F << 8) | (0x3F << 16))
        };
        let txdctl = if i219 {
            // Linux ich8lan.c: GRAN=1, COUNT_DESC=1, WTHRESH=1, PTHRESH=31 (no HTHRESH/bit25).
            txdctl_base | TXDCTL_ICH_WB
        } else {
            txdctl_base | TXDCTL_DMA_BURST | TXDCTL_ENABLE
        };
        hal.mmio_write32(mmio_base + REG_TXDCTL, txdctl);
        // Linux e1000e erratum workaround: set TXDCTL(1) to the same value as TXDCTL(0).
        hal.mmio_write32(mmio_base + REG_TXDCTL + 0x100, txdctl);

        if !i219 {
            for _ in 0..1_000 {
                if (hal.mmio_read32(mmio_base + REG_TXDCTL) & TXDCTL_ENABLE) != 0 {
                    break;
                }
            }
        }

        hal.mmio_write32(mmio_base + REG_TCTL, tctl);

        // On PCH LOMs (I217/I218/I219), TDT writes while TCTL.EN == 0 may be ignored.
        let post_tdh = rings.sync_hw_tdh(hal.mmio_read32(mmio_base + REG_TDH));
        if hal.mmio_read32(mmio_base + REG_TDT) != post_tdh as u32 {
            Self::safe_write_tail(&hal, mmio_base, REG_TDT, post_tdh as u32);
        }

        Ok(Self {
            pci,
            mmio_base,
            hal,
            mac,
            rings,
        })
    }

    pub fn mac_address(&self) -> [u8; 6] {
        self.mac
    }

    pub fn is_link_up(&self) -> bool {
        let status = self.mmio_read(REG_STATUS);
        status != 0xFFFF_FFFF && (status & (1 << 1)) != 0
    }

    /// Reclaims completed TX descriptors (via `TxDesc.status & 1`)
    /// and returns `true` if at least one TX descriptor slot is free.
    pub fn can_transmit(&mut self) -> bool {
        self.rings.can_transmit()
    }

    /// Submits `packet` to the TX ring if `can_transmit()` is true. Never spin-waits or resets the TX ring.
    pub fn transmit(&mut self, packet: &[u8]) -> Result<()> {
        let hal = &self.hal;
        let base = self.mmio_base;
        self.rings.transmit(
            packet,
            "Invalid e1000 packet length",
            "E1000 TX ring is full",
            |tdt| Self::safe_write_tail(hal, base, REG_TDT, tdt),
        )
    }

    /// Returns `true` if the current RX descriptor has `DD` (`status & 1`) set.
    pub fn has_packets(&self) -> bool {
        self.rings.has_packets()
    }

    /// Receives the next packet into `buf`, replenishes the RX descriptor (`status = 0`),
    /// updates `REG_RDT` to the replenished descriptor index (so `RDT` always trails `rx_cur`),
    /// and advances `rx_cur`. Returns `None` if no valid packet is ready.
    pub fn receive(&mut self, buf: &mut [u8]) -> Option<usize> {
        let hal = &self.hal;
        let base = self.mmio_base;
        self.rings
            .receive(buf, |rdt| Self::safe_write_tail(hal, base, REG_RDT, rdt))
    }

    pub fn read_stats(&self) -> E1000Stats {
        E1000Stats {
            gprc: self.mmio_read(REG_GPRC),
            gptc: self.mmio_read(REG_GPTC),
            mpc: self.mmio_read(REG_MPC),
            rnbc: self.mmio_read(REG_RNBC),
            crcerrs: self.mmio_read(REG_CRCERRS),
            rdh: self.mmio_read(REG_RDH),
            rdt: self.mmio_read(REG_RDT),
            tdh: self.mmio_read(REG_TDH),
            tdt: self.mmio_read(REG_TDT),
            status: self.mmio_read(REG_STATUS),
            tctl: self.mmio_read(REG_TCTL),
            txdctl: self.mmio_read(REG_TXDCTL),
            rctl: self.mmio_read(REG_RCTL),
            rxdctl: self.mmio_read(REG_RXDCTL),
        }
    }
}

impl<H: Hal> Drop for E1000Device<H> {
    fn drop(&mut self) {
        self.mmio_write(REG_RCTL, 0);
        self.mmio_write(REG_TCTL, 0);
        self.mmio_write(REG_RXDCTL, 0);
        self.mmio_write(REG_TXDCTL, 0);
        self.mmio_write(REG_IMC, 0xFFFF_FFFF);
        let _ = self.mmio_read(REG_ICR);

        let rx_stopped =
            wait_reg_clear(&self.hal, self.mmio_base, REG_RXDCTL, RXDCTL_ENABLE, 50_000);
        let tx_stopped =
            wait_reg_clear(&self.hal, self.mmio_base, REG_TXDCTL, TXDCTL_ENABLE, 50_000);
        let cmd = self.pci.read_u16(&self.hal, 0x04);
        if cmd != 0xFFFF && (cmd & 0x0004) != 0 {
            self.pci.write_u16(&self.hal, 0x04, cmd & !0x0004);
        }
        fence(Ordering::SeqCst);

        if rx_stopped && tx_stopped {
            self.rings.free(&self.hal);
        }
    }
}

/// Returns `true` if `pci` is a supported Intel `e1000` / `e1000e` (8254x, 8256x, 82571..82574L,
/// 82577..82579, 82583V, I217, I218, I219) 1GbE controller.
/// Rejects incompatible `e100` (`0x1229`), `igb` (82575/82576/82580/I210/I211/I350), `igc` (I225/I226),
/// `ixgbe` (10GbE), `i40e` (40GbE), `ice` (100GbE), and Intel Wi-Fi adapters.
pub fn probe(pci: &PciDevice) -> bool {
    if pci.vendor_id != 0x8086 || pci.class_code != 0x02 || pci.subclass != 0x00 {
        return false;
    }
    matches!(
        pci.device_id,
        // 8254x (e1000 / QEMU e1000)
        0x1000..=0x1004
            | 0x1008..=0x101A
            | 0x101D..=0x101E
            | 0x1026..=0x1028
            | 0x1075..=0x107C
            | 0x108A
            | 0x1099
            | 0x10B5
            // 82571 / 82572 / 82573 / 82574L / 82583V (e1000e discrete PCIe & QEMU e1000e)
            | 0x105E..=0x1060
            | 0x107D..=0x107F
            | 0x108B..=0x108C
            | 0x1096
            | 0x1098
            | 0x109A
            | 0x10A4..=0x10A5
            | 0x10B9..=0x10BC
            | 0x10CB
            | 0x10D3
            | 0x10D5
            | 0x10D9..=0x10DA
            | 0x10F6
            | 0x150C
            // ICH8 / ICH9 / ICH10 / PCH / 82567 / 82577 / 82578 / 82579 LOM
            | 0x1049..=0x104D
            | 0x10BD..=0x10C5
            | 0x10CC..=0x10CE
            | 0x10DE..=0x10DF
            | 0x10E5
            | 0x10EA..=0x10EF
            | 0x10F5
            | 0x1501..=0x1503
            | 0x294C
            // I217 / I218 / I219 PCH LOM (Lynx Point through Arrow / Lunar Lake)
            | 0x0D4C..=0x0D4F
            | 0x0D53
            | 0x0D55
            | 0x0DC5..=0x0DC8
            | 0x153A..=0x153B
            | 0x1559..=0x155A
            | 0x156F..=0x1570
            | 0x15A0..=0x15A3
            | 0x15B7..=0x15B9
            | 0x15BB..=0x15BE
            | 0x15D6..=0x15D8
            | 0x15E3
            | 0x15F4
            | 0x15F9..=0x15FC
            | 0x1A1C..=0x1A1F
            | 0x550A..=0x550F
            | 0x57A0..=0x57A1
    )
}
