//! Transport settings shared by the client and its socket workers.
use std::time::Duration;

// The optional observer has one channel and one equally bounded overflow queue.
pub(crate) const fn peer_event_capacity() -> usize {
    512
}

pub(crate) struct TcpRelay;

impl TcpRelay {
    pub(crate) const fn queue_capacity() -> usize {
        64
    }

    pub(crate) const fn buffer_size() -> usize {
        32 * 1024
    }

    pub(crate) const fn write_batch() -> usize {
        32
    }

    pub(crate) const fn connect_timeout() -> Duration {
        Duration::from_secs(2)
    }

    pub(crate) const fn reconnect_delay() -> Duration {
        Duration::from_millis(200)
    }

    pub(crate) const fn write_timeout() -> Duration {
        Duration::from_secs(5)
    }

    pub(crate) fn read_timeout(keepalive: Duration) -> Duration {
        keepalive
            .saturating_add(Duration::from_secs(3))
            .min(crate::RELAY_TCP_IDLE_TIMEOUT)
    }

    pub(crate) const fn health_interval() -> Duration {
        Duration::from_millis(750)
    }

    pub(crate) const fn health_probes() -> u8 {
        2
    }
}

pub(crate) const fn udp_retry_delay() -> Duration {
    Duration::from_millis(100)
}

pub(crate) fn accept_retry_delay(previous: Duration) -> Duration {
    (previous * 2).clamp(Duration::from_millis(50), Duration::from_secs(1))
}
