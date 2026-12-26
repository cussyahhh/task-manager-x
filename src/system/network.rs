//! Network adapters and their throughput.

use super::win::*;
use std::time::Instant;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::*;

#[derive(Clone, Debug, Default)]
pub struct NetSample {
    pub luid: u64,
    /// Connection name, such as "Ethernet".
    pub alias: String,
    pub description: String,
    pub kind: &'static str,
    /// Bits per second.
    pub link_bps: Option<u64>,
    pub rx_bps: u64,
    pub tx_bps: u64,
    /// Bytes since the adapter last came up.
    pub rx_total: u64,
    pub tx_total: u64,
}

/// Bytes received and sent, and when they were read.
type Totals = (u64, u64, Instant);

#[derive(Default)]
pub struct NetCollector {
    adapters: Vec<(NetSample, Option<Totals>)>,
}

fn kind(ty: u32) -> Option<&'static str> {
    Some(match ty {
        6 => "Ethernet",
        71 => "Wi-Fi",
        243 | 244 => "Mobile broadband",
        23 | 53 | 131 => "VPN or virtual",
        _ => return None,
    })
}

impl NetCollector {
    /// Lists connected adapters. Filter drivers and disconnected ports are left out.
    pub fn rescan(&mut self) {
        let mut old = std::mem::take(&mut self.adapters);
        unsafe {
            let mut table = std::ptr::null_mut();
            if GetIfTable2(&mut table).is_err() {
                self.adapters = old;
                return;
            }
            let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
            for r in rows {
                // Bit 1 marks NDIS filter layers, which repeat the traffic of the adapter below them.
                let filter = r.InterfaceAndOperStatusFlags._bitfield & 0b10 != 0;
                let Some(kind) = kind(r.Type) else { continue };
                if filter || r.OperStatus != IfOperStatusUp || r.MediaConnectState != MediaConnectStateConnected {
                    continue;
                }
                // WAN miniports are always "connected" but have no link and never carry traffic themselves.
                if matches!(r.ReceiveLinkSpeed, 0 | u64::MAX) && r.InOctets == 0 && r.OutOctets == 0 {
                    continue;
                }
                let luid = r.InterfaceLuid.Value;
                if let Some(i) = old.iter().position(|a| a.0.luid == luid) {
                    self.adapters.push(old.swap_remove(i));
                } else {
                    let s = NetSample {
                        luid,
                        alias: from_wide(&r.Alias),
                        description: from_wide(&r.Description),
                        kind,
                        ..Default::default()
                    };
                    self.adapters.push((s, None));
                }
            }
            FreeMibTable(table as *const _);
        }
        self.adapters.sort_by_key(|(s, _)| (s.kind.starts_with("VPN"), s.description.contains("Virtual"), s.luid));
    }

    pub fn sample(&mut self, out: &mut Vec<NetSample>) {
        for (s, prev) in &mut self.adapters {
            let mut row = MIB_IF_ROW2::default();
            row.InterfaceLuid.Value = s.luid;
            if unsafe { GetIfEntry2(&mut row) }.is_err() {
                continue;
            }
            let now = Instant::now();
            let (rx, tx) = (row.InOctets, row.OutOctets);
            if let Some((prx, ptx, t)) = *prev {
                let secs = now.duration_since(t).as_secs_f64();
                if secs > 0.0 {
                    s.rx_bps = (rx.saturating_sub(prx) as f64 / secs) as u64;
                    s.tx_bps = (tx.saturating_sub(ptx) as f64 / secs) as u64;
                }
            }
            *prev = Some((rx, tx, now));
            (s.rx_total, s.tx_total) = (rx, tx);
            let link = row.ReceiveLinkSpeed.min(row.TransmitLinkSpeed);
            s.link_bps = (link > 0 && link < u64::MAX / 2).then_some(link);
        }
        out.resize_with(self.adapters.len(), Default::default);
        for ((s, _), o) in self.adapters.iter().zip(out) {
            if o.luid == s.luid && o.alias == s.alias {
                (o.rx_bps, o.tx_bps, o.rx_total, o.tx_total, o.link_bps) =
                    (s.rx_bps, s.tx_bps, s.rx_total, s.tx_total, s.link_bps);
            } else {
                *o = s.clone();
            }
        }
    }
}
