pub struct BytesFmt(pub u64);

impl core::fmt::Display for BytesFmt {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let w = f.width().unwrap_or(0);
        let prc = f.precision().unwrap_or(2);
        if self.0 < 1 << 10 {
            return write!(f, "{:1$} B", self.0, w.saturating_sub(2));
        }

        const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
        let exp = (self.0.ilog2() / 10).min(UNITS.len() as u32) as usize;
        let unit = UNITS[exp - 1];
        let scale = 1u64 << (10 * exp);
        write!(
            f,
            "{:1$.2$} {unit}",
            self.0 as f64 / scale as f64,
            w.saturating_sub(unit.len() + 1),
            prc
        )
    }
}
