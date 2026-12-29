// SPDX-License-Identifier: MIT OR Apache-2.0
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use embassy_time::Instant;

const CAP: usize = 2048;

pub struct Ring {
    buf: [u8; CAP],
    start: usize,
    len: usize,
}

impl Ring {
    const fn new() -> Self {
        Self {
            buf: [0; CAP],
            start: 0,
            len: 0,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.len == CAP {
                self.start = self.start.saturating_add(1) % CAP;
                self.len = self.len.saturating_sub(1);
            }
            let idx = self.start.saturating_add(self.len) % CAP;
            if let Some(slot) = self.buf.get_mut(idx) {
                *slot = b;
                self.len = self.len.saturating_add(1);
            }
        }
    }

    pub fn snapshot(&self, out: &mut [u8]) -> usize {
        let n = core::cmp::min(out.len(), self.len);
        for i in 0..n {
            let src = self.start.saturating_add(i) % CAP;
            if let (Some(dst), Some(b)) = (out.get_mut(i), self.buf.get(src)) {
                *dst = *b;
            }
        }
        n
    }
}

pub static RING: Mutex<CriticalSectionRawMutex, Ring> = Mutex::new(Ring::new());
pub static PULSE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

pub fn log(msg: &[u8]) {
    try_log(msg);
}

pub fn log_i16(prefix: &[u8], n: i16) {
    let mut line = [0u8; 48];
    let mut pos = 0;
    pos = copy_at(&mut line, pos, prefix);
    if n < 0 {
        pos = copy_at(&mut line, pos, b"-");
        pos = write_u32_at(&mut line, pos, u32::from(n.unsigned_abs()));
    } else {
        pos = write_u32_at(&mut line, pos, u32::from(n as u16));
    }
    pos = copy_at(&mut line, pos, b"\n");
    if let Some(slice) = line.get(..pos) {
        try_log(slice);
    }
}

pub fn log_u32(prefix: &[u8], n: u32) {
    let mut line = [0u8; 48];
    let mut pos = 0;
    pos = copy_at(&mut line, pos, prefix);
    pos = write_u32_at(&mut line, pos, n);
    pos = copy_at(&mut line, pos, b"\n");
    if let Some(slice) = line.get(..pos) {
        try_log(slice);
    }
}

pub fn log_rx(from: u32, text: &[u8]) {
    let mut line = [0u8; 280];
    let mut pos = 0;
    pos = copy_at(&mut line, pos, b"rx from=");
    pos = write_u32_at(&mut line, pos, from);
    pos = copy_at(&mut line, pos, b" text=");
    let take = core::cmp::min(text.len(), 200);
    if let Some(t) = text.get(..take) {
        pos = copy_at(&mut line, pos, t);
    }
    pos = copy_at(&mut line, pos, b"\n");
    if let Some(slice) = line.get(..pos) {
        try_log(slice);
    }
}

pub fn log_ip(prefix: &[u8], oct: [u8; 4]) {
    let mut line = [0u8; 64];
    let mut pos = 0;
    pos = copy_at(&mut line, pos, prefix);
    for i in 0..4 {
        if i > 0 {
            pos = copy_at(&mut line, pos, b".");
        }
        let v = oct.get(i).copied().unwrap_or(0);
        pos = write_u32_at(&mut line, pos, u32::from(v));
    }
    pos = copy_at(&mut line, pos, b"\n");
    if let Some(slice) = line.get(..pos) {
        try_log(slice);
    }
}

fn try_log(msg: &[u8]) {
    let mut line = [0u8; 320];
    let mut pos = 0;
    pos = copy_at(&mut line, pos, b"t=");
    pos = write_u32_at(&mut line, pos, Instant::now().as_millis() as u32);
    pos = copy_at(&mut line, pos, b" ");
    pos = copy_at(&mut line, pos, msg);
    if !msg.ends_with(b"\n") {
        pos = copy_at(&mut line, pos, b"\n");
    }
    let Some(slice) = line.get(..pos) else {
        return;
    };
    if let Ok(mut ring) = RING.try_lock() {
        ring.push(slice);
    }
    PULSE.signal(());
}

fn copy_at(buf: &mut [u8], pos: usize, bytes: &[u8]) -> usize {
    let Some(dst) = buf.get_mut(pos..) else {
        return pos;
    };
    let n = core::cmp::min(dst.len(), bytes.len());
    if let (Some(d), Some(s)) = (dst.get_mut(..n), bytes.get(..n)) {
        d.copy_from_slice(s);
        return pos.saturating_add(n);
    }
    pos
}

fn write_u32_at(buf: &mut [u8], pos: usize, mut n: u32) -> usize {
    let mut digits = [0u8; 10];
    let mut i = 0usize;
    if n == 0 {
        if let Some(slot) = digits.get_mut(0) {
            *slot = b'0';
            i = 1;
        }
    } else {
        while n > 0 && i < digits.len() {
            if let Some(slot) = digits.get_mut(i) {
                *slot = b'0' + (n % 10) as u8;
                i = i.saturating_add(1);
            }
            n /= 10;
        }
    }
    let mut out = pos;
    while i > 0 {
        i = i.saturating_sub(1);
        if let Some(&d) = digits.get(i) {
            out = copy_at(buf, out, &[d]);
        }
    }
    out
}
