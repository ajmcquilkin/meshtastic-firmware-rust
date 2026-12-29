// SPDX-License-Identifier: MIT OR Apache-2.0

use core::future::pending;
use core::sync::atomic::{AtomicBool, AtomicI8, AtomicI16, Ordering};

use embassy_nrf::gpio::{Input, Level, Output, OutputDrive, Pull};
use embassy_nrf::spim::Spim;
use embassy_nrf::{Peri, peripherals};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use mesh_node::{Event, Signal};
use mesh_shell_shared::Radio;
use mesh_shell_shared::sx1262::{
    self, IRQ_ALL, IRQ_CAD_MASK, IRQ_RX_MASK, IRQ_TX_MASK, OP_CLR_IRQ, OP_GET_IRQ,
    OP_GET_PACKET_STATUS, OP_GET_RX_BUFFER, OP_READ_BUFFER, OP_SET_CAD, OP_SET_CAD_PARAMS,
    OP_SET_DIO_IRQ, OP_SET_PACKET, OP_SET_STANDBY, OP_WRITE_BUFFER, STDBY_RC, cad_busy, cad_params,
    cmd_bytes6, cmd_bytes7, cmd_set_rx, cmd_set_tx, dio_irq, packet_params,
    packet_status_to_signal, rx_ok, tx_ok,
};
use mesh_wire::Frame;

use crate::logbuf;

pub static TX_ARMED: AtomicBool = AtomicBool::new(false);
static LAST_RSSI: AtomicI16 = AtomicI16::new(0);
static LAST_SNR_Q: AtomicI8 = AtomicI8::new(0);

pub fn tx_armed() -> bool {
    TX_ARMED.load(Ordering::Relaxed)
}

pub fn set_tx_armed(armed: bool) {
    TX_ARMED.store(armed, Ordering::Relaxed);
}

pub fn last_rssi_dbm() -> i16 {
    LAST_RSSI.load(Ordering::Relaxed)
}

pub fn last_snr_quarter() -> i8 {
    LAST_SNR_Q.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug)]
pub struct RadioError;

pub struct Sx1262Radio {
    spi: Spim<'static>,
    cs: Output<'static>,
    reset: Output<'static>,
    busy: Input<'static>,
    dio1: Input<'static>,
    _ant: Output<'static>,
    ready: bool,
    rx: [u8; mesh_wire::MAX_FRAME],
    rx_len: usize,
    signal: Signal,
}

impl Sx1262Radio {
    pub fn new(
        spi: Spim<'static>,
        cs: Peri<'static, peripherals::P1_10>,
        reset: Peri<'static, peripherals::P1_06>,
        busy: Peri<'static, peripherals::P1_14>,
        dio1: Peri<'static, peripherals::P1_15>,
        ant: Peri<'static, peripherals::P1_05>,
    ) -> Self {
        Self {
            spi,
            cs: Output::new(cs, Level::High, OutputDrive::Standard),
            reset: Output::new(reset, Level::High, OutputDrive::Standard),
            busy: Input::new(busy, Pull::None),
            dio1: Input::new(dio1, Pull::Down),
            _ant: Output::new(ant, Level::High, OutputDrive::Standard),
            ready: false,
            rx: [0; mesh_wire::MAX_FRAME],
            rx_len: 0,
            signal: Signal::from_snr(mesh_router::Snr::from_db(0)),
        }
    }

    pub async fn init(&mut self) -> Result<(), RadioError> {
        Timer::after(Duration::from_millis(10)).await;
        self.reset.set_low();
        Timer::after(Duration::from_millis(2)).await;
        self.reset.set_high();
        Timer::after(Duration::from_millis(20)).await;
        self.wait_busy().await?;
        for cmd in sx1262::init_cmds() {
            self.write_cmd(cmd.opcode, cmd.args()).await?;
        }
        self.write_cmd(OP_SET_DIO_IRQ, &dio_irq(IRQ_ALL)).await?;
        let rx = cmd_set_rx();
        self.write_cmd(rx.opcode, rx.args()).await?;
        self.ready = true;
        logbuf::log(b"sx1262 init");
        Ok(())
    }

    async fn wait_busy(&mut self) -> Result<(), RadioError> {
        let start = Instant::now();
        while self.busy.is_high() {
            if start.elapsed() > Duration::from_millis(150) {
                return Err(RadioError);
            }
            Timer::after(Duration::from_micros(50)).await;
        }
        Ok(())
    }

    async fn write_cmd(&mut self, opcode: u8, args: &[u8]) -> Result<(), RadioError> {
        self.wait_busy().await?;
        let mut buf = [0u8; 9];
        if let Some(slot) = buf.get_mut(0) {
            *slot = opcode;
        }
        let n = core::cmp::min(args.len(), 8);
        if let (Some(dst), Some(src)) = (buf.get_mut(1..1usize.saturating_add(n)), args.get(..n)) {
            dst.copy_from_slice(src);
        }
        let total = 1usize.saturating_add(n);
        let Some(slice) = buf.get(..total) else {
            return Err(RadioError);
        };
        self.cs.set_low();
        let res = self.spi.write(slice).await;
        self.cs.set_high();
        res.map_err(|_| RadioError)?;
        self.wait_busy().await
    }

    async fn read_cmd(&mut self, opcode: u8, out: &mut [u8]) -> Result<(), RadioError> {
        self.wait_busy().await?;
        let mut buf = [0u8; 8];
        let n = core::cmp::min(out.len(), 6);
        let Some(read) = buf.get_mut(..n.saturating_add(1)) else {
            return Err(RadioError);
        };
        self.cs.set_low();
        let w = self.spi.write(&[opcode]).await;
        let r = self.spi.read(read).await;
        self.cs.set_high();
        w.map_err(|_| RadioError)?;
        r.map_err(|_| RadioError)?;
        let data = buf.get(1..1usize.saturating_add(n)).unwrap_or(&[]);
        if let (Some(dst), Some(src)) = (out.get_mut(..n), data.get(..n)) {
            dst.copy_from_slice(src);
        }
        self.wait_busy().await
    }

    async fn write_buffer(&mut self, data: &[u8]) -> Result<(), RadioError> {
        self.wait_busy().await?;
        self.cs.set_low();
        let w1 = self.spi.write(&[OP_WRITE_BUFFER, 0]).await;
        let w2 = self.spi.write(data).await;
        self.cs.set_high();
        w1.map_err(|_| RadioError)?;
        w2.map_err(|_| RadioError)?;
        self.wait_busy().await
    }

    async fn read_buffer(&mut self, offset: u8, out: &mut [u8]) -> Result<(), RadioError> {
        self.wait_busy().await?;
        let mut dummy = [0u8; 1];
        self.cs.set_low();
        let w = self.spi.write(&[OP_READ_BUFFER, offset]).await;
        let d = self.spi.read(&mut dummy).await;
        let r = self.spi.read(out).await;
        self.cs.set_high();
        w.map_err(|_| RadioError)?;
        d.map_err(|_| RadioError)?;
        r.map_err(|_| RadioError)?;
        self.wait_busy().await
    }

    async fn irq_status(&mut self) -> Result<u16, RadioError> {
        let mut buf = [0u8; 2];
        self.read_cmd(OP_GET_IRQ, &mut buf).await?;
        match buf {
            [hi, lo] => Ok(u16::from_be_bytes([hi, lo])),
        }
    }

    async fn clear_irq(&mut self) -> Result<(), RadioError> {
        self.write_cmd(OP_CLR_IRQ, &[0xFF, 0xFF]).await
    }

    async fn enter_rx(&mut self) -> Result<(), RadioError> {
        self.write_cmd(OP_SET_DIO_IRQ, &dio_irq(IRQ_RX_MASK))
            .await?;
        let rx = cmd_set_rx();
        self.write_cmd(rx.opcode, rx.args()).await
    }

    async fn wait_dio1(&mut self, ms: u64) -> Result<(), RadioError> {
        match with_timeout(Duration::from_millis(ms), self.dio1.wait_for_high()).await {
            Ok(()) => Ok(()),
            Err(_) => Err(RadioError),
        }
    }

    /// Drop a stale DIO1 IRQ so `wait_for_high` cannot complete before CAD/TX starts.
    async fn idle_for_tx(&mut self) -> Result<(), RadioError> {
        self.write_cmd(OP_SET_STANDBY, &[STDBY_RC]).await?;
        self.clear_irq().await?;
        if self.dio1.is_high() {
            let _ = with_timeout(Duration::from_millis(50), self.dio1.wait_for_low()).await;
        }
        if self.dio1.is_high() {
            Err(RadioError)
        } else {
            Ok(())
        }
    }

    async fn run_cad(&mut self) -> Result<bool, RadioError> {
        self.write_cmd(OP_SET_DIO_IRQ, &dio_irq(IRQ_CAD_MASK))
            .await?;
        let params = cmd_bytes7(OP_SET_CAD_PARAMS, cad_params());
        self.write_cmd(params.opcode, params.args()).await?;
        self.write_cmd(OP_SET_CAD, &[]).await?;
        if self.wait_dio1(200).await.is_err() {
            let _ = self.clear_irq().await;
            return Err(RadioError);
        }
        let irq = self.irq_status().await.unwrap_or(0);
        let _ = self.clear_irq().await;
        if self.dio1.is_high() {
            let _ = with_timeout(Duration::from_millis(50), self.dio1.wait_for_low()).await;
        }
        Ok(cad_busy(irq))
    }

    async fn emit_tx(&mut self, frame: &Frame) -> Result<(), RadioError> {
        let bytes = frame.as_bytes();
        let len = u8::try_from(bytes.len()).map_err(|_| RadioError)?;
        self.write_buffer(bytes).await?;
        let pkt = cmd_bytes6(OP_SET_PACKET, packet_params(len));
        self.write_cmd(pkt.opcode, pkt.args()).await?;
        self.write_cmd(OP_SET_DIO_IRQ, &dio_irq(IRQ_TX_MASK))
            .await?;
        if self.dio1.is_high() {
            let _ = with_timeout(Duration::from_millis(50), self.dio1.wait_for_low()).await;
        }
        let tx = cmd_set_tx();
        self.write_cmd(tx.opcode, tx.args()).await?;
        let dio = self.wait_dio1(3_000).await;
        let irq = self.irq_status().await.unwrap_or(0);
        let _ = self.clear_irq().await;
        if dio.is_err() || !tx_ok(irq) {
            logbuf::log_u32(b"lora tx fail irq=", u32::from(irq));
            Err(RadioError)
        } else {
            Ok(())
        }
    }

    async fn cad_then_tx(&mut self, frame: &Frame) -> Result<(), RadioError> {
        logbuf::log(b"lora tx");
        if let Ok(header) = frame.header() {
            if let Some(id) = header.id {
                logbuf::log_u32(b"lora tx id=", id.get());
            }
        }
        // Last two rounds skip CAD: MuxRadio treats LoRa Err + UDP Ok as success,
        // so a single CAD miss would never retry at the router.
        for round in 0..6u8 {
            if self.idle_for_tx().await.is_err() {
                logbuf::log(b"lora tx dio stuck");
                Timer::after(Duration::from_millis(20)).await;
                continue;
            }
            if round < 4 {
                match self.run_cad().await {
                    Ok(true) => {
                        logbuf::log(b"lora cad busy");
                        Timer::after(Duration::from_millis(20)).await;
                        continue;
                    }
                    Ok(false) => {}
                    Err(_) => {
                        logbuf::log(b"lora cad timeout");
                        continue;
                    }
                }
            }
            if self.emit_tx(frame).await.is_ok() {
                logbuf::log(b"lora tx ok");
                let _ = self.enter_rx().await;
                return Ok(());
            }
        }
        let _ = self.enter_rx().await;
        Err(RadioError)
    }

    async fn take_rx(&mut self) -> Result<bool, RadioError> {
        let irq = self.irq_status().await?;
        let _ = self.clear_irq().await;
        if !rx_ok(irq) {
            return Ok(false);
        }
        let mut meta = [0u8; 2];
        self.read_cmd(OP_GET_RX_BUFFER, &mut meta).await?;
        let len = usize::from(meta.first().copied().unwrap_or(0));
        let offset = meta.get(1).copied().unwrap_or(0);
        if len == 0 || len > self.rx.len() {
            return Ok(false);
        }
        let mut tmp = [0u8; mesh_wire::MAX_FRAME];
        let Some(dst) = tmp.get_mut(..len) else {
            return Ok(false);
        };
        self.read_buffer(offset, dst).await?;
        let Some(rx) = self.rx.get_mut(..len) else {
            return Ok(false);
        };
        rx.copy_from_slice(dst);
        let mut stat = [0u8; 3];
        self.read_cmd(OP_GET_PACKET_STATUS, &mut stat).await?;
        let rssi = stat.first().copied().unwrap_or(0);
        let snr = stat.get(1).copied().unwrap_or(0) as i8;
        self.signal = packet_status_to_signal(rssi, snr);
        self.rx_len = len;
        LAST_RSSI.store(self.signal.rssi_dbm, Ordering::Relaxed);
        LAST_SNR_Q.store(self.signal.snr.quarter_db(), Ordering::Relaxed);
        logbuf::log_i16(b"lora rssi=", self.signal.rssi_dbm);
        logbuf::log_i16(b"lora snr_q=", i16::from(self.signal.snr.quarter_db()));
        Ok(true)
    }
}

impl Radio for Sx1262Radio {
    type Error = RadioError;

    async fn start_transmit(&mut self, frame: &Frame) -> Result<(), Self::Error> {
        if !tx_armed() {
            return Ok(());
        }
        if !self.ready {
            return Ok(());
        }
        self.cad_then_tx(frame).await
    }

    async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
        if !self.ready {
            pending().await
        }
        loop {
            self.dio1.wait_for_high().await;
            match self.take_rx().await {
                Ok(true) => break,
                Ok(false) => {}
                Err(_) => {
                    Timer::after(Duration::from_millis(5)).await;
                }
            }
        }
        let bytes = self.rx.get(..self.rx_len).unwrap_or(&[]);
        Ok(Event::Received {
            bytes,
            signal: self.signal,
        })
    }
}

pub fn spi1_config() -> embassy_nrf::spim::Config {
    let mut cfg = embassy_nrf::spim::Config::default();
    cfg.frequency = embassy_nrf::spim::Frequency::M2;
    cfg
}
