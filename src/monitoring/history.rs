//! Fixed-size history for the charts.

use super::metrics::Snapshot;

/// Ring buffer of samples, newest last.
#[derive(Clone, Debug, Default)]
pub struct Ring {
    buf: Vec<f32>,
    start: usize,
    cap: usize,
}

impl Ring {
    pub fn new(cap: usize) -> Self {
        Self { buf: Vec::new(), start: 0, cap: cap.max(2) }
    }

    pub fn push(&mut self, v: f32) {
        if self.cap == 0 {
            self.cap = 60;
        }
        if self.buf.len() < self.cap {
            self.buf.push(v);
        } else {
            self.buf[self.start] = v;
            self.start = (self.start + 1) % self.cap;
        }
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = f32> + ExactSizeIterator + '_ {
        let n = self.buf.len();
        (0..n).map(move |i| self.buf[(self.start + i) % n])
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
    pub fn capacity(&self) -> usize {
        self.cap
    }
    pub fn last(&self) -> Option<f32> {
        self.iter().next_back()
    }
    pub fn max(&self) -> f32 {
        self.buf.iter().copied().fold(0.0, f32::max)
    }

    /// Keeps the newest samples.
    pub fn set_capacity(&mut self, cap: usize) {
        let cap = cap.max(2);
        if cap == self.cap {
            return;
        }
        let skip = self.buf.len().saturating_sub(cap);
        self.buf = self.iter().skip(skip).collect();
        self.start = 0;
        self.cap = cap;
    }
}

#[derive(Default)]
pub struct GpuHistory {
    pub util: Ring,
    pub vram: Ring,
    pub temp: Ring,
    pub power: Ring,
}

#[derive(Default)]
pub struct DiskHistory {
    pub number: u32,
    pub active: Ring,
    pub read: Ring,
    pub write: Ring,
}

#[derive(Default)]
pub struct NetHistory {
    pub luid: u64,
    pub rx: Ring,
    pub tx: Ring,
}

pub struct History {
    cap: usize,
    pub cpu: Ring,
    pub cores: Vec<Ring>,
    pub mem: Ring,
    pub commit: Ring,
    pub gpus: Vec<GpuHistory>,
    pub disks: Vec<DiskHistory>,
    pub nets: Vec<NetHistory>,
}

impl History {
    pub fn new(cap: usize) -> Self {
        let r = || Ring::new(cap);
        Self { cap, cpu: r(), cores: vec![], mem: r(), commit: r(), gpus: vec![], disks: vec![], nets: vec![] }
    }

    fn each(&mut self, mut f: impl FnMut(&mut Ring)) {
        [&mut self.cpu, &mut self.mem, &mut self.commit].into_iter().for_each(&mut f);
        self.cores.iter_mut().for_each(&mut f);
        self.gpus.iter_mut().flat_map(|g| [&mut g.util, &mut g.vram, &mut g.temp, &mut g.power]).for_each(&mut f);
        self.disks.iter_mut().flat_map(|d| [&mut d.active, &mut d.read, &mut d.write]).for_each(&mut f);
        self.nets.iter_mut().flat_map(|n| [&mut n.rx, &mut n.tx]).for_each(&mut f);
    }

    pub fn set_capacity(&mut self, cap: usize) {
        self.cap = cap;
        self.each(|r| r.set_capacity(cap));
    }

    pub fn push(&mut self, s: &Snapshot) {
        let cap = self.cap;
        let ring = || Ring::new(cap);
        self.cpu.push(s.cpu.total);
        self.cores.resize_with(s.cpu.cores.len(), ring);
        self.cores.iter_mut().zip(&s.cpu.cores).for_each(|(r, v)| r.push(*v));
        self.mem.push(s.mem.used_pct());
        self.commit.push(s.mem.commit_pct());

        self.gpus.resize_with(s.gpus.len(), || GpuHistory { util: ring(), vram: ring(), temp: ring(), power: ring() });
        for (h, g) in self.gpus.iter_mut().zip(&s.gpus) {
            // A missing reading adds no point, so a chart never shows a made-up zero.
            let put = |r: &mut Ring, v: Option<f32>| v.into_iter().for_each(|v| r.push(v));
            put(&mut h.util, g.util);
            put(&mut h.vram, g.vram_pct());
            put(&mut h.temp, g.temp_c);
            put(&mut h.power, g.power_w);
        }

        // Drives and adapters come and go, so they are matched by identity rather than position.
        self.disks.retain(|h| s.disks.iter().any(|d| d.number == h.number));
        for d in &s.disks {
            let i = self.disks.iter().position(|h| h.number == d.number).unwrap_or_else(|| {
                self.disks.push(DiskHistory { number: d.number, active: ring(), read: ring(), write: ring() });
                self.disks.len() - 1
            });
            let h = &mut self.disks[i];
            d.active.into_iter().for_each(|v| h.active.push(v));
            h.read.push(d.read_bps as f32);
            h.write.push(d.write_bps as f32);
        }
        self.nets.retain(|h| s.nets.iter().any(|n| n.luid == h.luid));
        for n in &s.nets {
            let i = self.nets.iter().position(|h| h.luid == n.luid).unwrap_or_else(|| {
                self.nets.push(NetHistory { luid: n.luid, rx: ring(), tx: ring() });
                self.nets.len() - 1
            });
            self.nets[i].rx.push(n.rx_bps as f32);
            self.nets[i].tx.push(n.tx_bps as f32);
        }
    }

    pub fn disk(&self, number: u32) -> Option<&DiskHistory> {
        self.disks.iter().find(|d| d.number == number)
    }
    pub fn net(&self, luid: u64) -> Option<&NetHistory> {
        self.nets.iter().find(|n| n.luid == luid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_wraps_and_resizes() {
        let mut r = Ring::new(3);
        (1..=5).for_each(|v| r.push(v as f32));
        assert_eq!(r.iter().collect::<Vec<_>>(), [3.0, 4.0, 5.0]);
        r.set_capacity(2);
        assert_eq!(r.iter().collect::<Vec<_>>(), [4.0, 5.0]);
        r.set_capacity(4);
        r.push(6.0);
        assert_eq!(r.iter().collect::<Vec<_>>(), [4.0, 5.0, 6.0]);
        assert_eq!(r.last(), Some(6.0));
    }
}
