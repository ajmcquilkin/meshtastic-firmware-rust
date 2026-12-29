// SPDX-License-Identifier: MIT OR Apache-2.0
//! Universal trait contracts. Shell tests map [`ContractError`] to a failure.

use core::future::poll_fn;
use core::pin::pin;
use core::task::Poll;

use crate::control::{Command, ControlError, Device, Outcome, handle};
use crate::{ClientInterface, Clock, Radio};
use mesh_data::DeviceConfig;
use mesh_node::{Delivery, PacketId, SendError};
use mesh_router::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContractError {
    ClockWentBackwards,
    ControlMismatch,
}

pub fn assert_clock_now_monotonic<C: Clock>(
    clock: &C,
    earlier: Instant,
) -> Result<(), ContractError> {
    if clock.now() < earlier {
        return Err(ContractError::ClockWentBackwards);
    }
    Ok(())
}

pub async fn assert_clock_contract<C: Clock>(clock: &C) -> Result<(), ContractError> {
    let t0 = clock.now();
    clock.sleep_until(t0).await;
    assert_clock_now_monotonic(clock, t0)?;
    Ok(())
}

/// Poll `next_event` once, drop the future, then poll again.
/// Dropping must not poison the radio (Meshtastic host/Embassy cancel-safety).
pub async fn assert_radio_cancel_safety<R: Radio>(radio: &mut R) -> Result<(), ContractError> {
    {
        let fut = radio.next_event();
        let mut fut = pin!(fut);
        poll_fn(|cx| {
            let _ = fut.as_mut().poll(cx);
            Poll::Ready(())
        })
        .await;
    }
    let fut = radio.next_event();
    let mut fut = pin!(fut);
    poll_fn(|cx| {
        let _ = fut.as_mut().poll(cx);
        Poll::Ready(())
    })
    .await;
    Ok(())
}

pub fn assert_client_records_result<I: ClientInterface>(
    client: &mut I,
    result: Result<PacketId, SendError>,
) -> Result<(), ContractError> {
    client.on_request_result(result);
    Ok(())
}

pub fn assert_client_accepts_delivery<I: ClientInterface>(
    client: &mut I,
    delivery: Delivery<'_>,
) -> Result<(), ContractError> {
    client.deliver(delivery);
    Ok(())
}

pub fn assert_control_boot_tx_inhibited<D: Device>(dev: &D) -> Result<(), ContractError> {
    if dev.config().lora.tx_enabled {
        return Err(ContractError::ControlMismatch);
    }
    Ok(())
}

pub fn assert_control_handle<D: Device>(
    dev: &mut D,
    cmd: Command<'_>,
    want: Result<Outcome, ControlError>,
) -> Result<(), ContractError> {
    if handle(dev, cmd) != want {
        return Err(ContractError::ControlMismatch);
    }
    Ok(())
}

pub fn assert_config_persists_across_reboot<D: Device>(
    rebooted: &D,
    want: DeviceConfig,
) -> Result<(), ContractError> {
    if rebooted.config() != want {
        return Err(ContractError::ControlMismatch);
    }
    Ok(())
}
