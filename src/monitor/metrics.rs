pub fn calculate_bandwidth_utilization(used: u64, capacity: u64) -> f64 {
    if capacity == 0 {
        return 0.0;
    }
    ((used as f64 / capacity as f64) * 100.0).clamp(0.0, 100.0)
}

/// Computes octet delta while safely accounting for 32-bit SNMP counter wrap-around
/// (`ifInOctets` / `ifOutOctets`) without treating small counter resets as wrap-arounds.
pub fn counter_octet_delta(
    prev_octets: u64,
    current_octets: u64,
    interval_seconds: u64,
    capacity_bps: u64,
) -> u64 {
    if current_octets >= prev_octets {
        return current_octets - prev_octets;
    }
    // Only consider 32-bit wrap when both readings fit in u32 and the wrapped delta
    // is plausible for the interface speed over the sampling interval.
    if prev_octets <= u32::MAX as u64 && current_octets <= u32::MAX as u64 {
        let wrapped = (u32::MAX as u64 + 1) - prev_octets + current_octets;
        let max_plausible = (capacity_bps / 8)
            .saturating_mul(interval_seconds.max(1))
            .saturating_mul(2);
        if max_plausible > 0 && wrapped <= max_plausible {
            return wrapped;
        }
    }
    0
}

pub fn calculate_bandwidth_utilization_from_delta(
    prev_octets: u64,
    current_octets: u64,
    interval_seconds: u64,
    capacity_bps: u64,
) -> f64 {
    if interval_seconds == 0 || capacity_bps == 0 {
        return 0.0;
    }

    let delta_octets =
        counter_octet_delta(prev_octets, current_octets, interval_seconds, capacity_bps);
    let throughput_bps = (delta_octets as f64 * 8.0) / interval_seconds as f64;
    ((throughput_bps / capacity_bps as f64) * 100.0).clamp(0.0, 100.0)
}

pub fn calculate_duplex_bandwidth_utilization_from_deltas(
    prev_in_octets: u64,
    current_in_octets: u64,
    prev_out_octets: u64,
    current_out_octets: u64,
    interval_seconds: u64,
    capacity_bps: u64,
) -> f64 {
    if interval_seconds == 0 || capacity_bps == 0 {
        return 0.0;
    }
    let in_delta = counter_octet_delta(
        prev_in_octets,
        current_in_octets,
        interval_seconds,
        capacity_bps,
    );
    let out_delta = counter_octet_delta(
        prev_out_octets,
        current_out_octets,
        interval_seconds,
        capacity_bps,
    );
    let in_bps = in_delta as f64 * 8.0 / interval_seconds as f64;
    let out_bps = out_delta as f64 * 8.0 / interval_seconds as f64;
    (in_bps.max(out_bps) / capacity_bps as f64 * 100.0).clamp(0.0, 100.0)
}

pub fn calculate_error_rate(errors: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    (errors as f64 / total as f64) * 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_duplex_uses_greater_direction_and_never_exceeds_capacity() {
        assert_eq!(
            calculate_duplex_bandwidth_utilization_from_deltas(
                0,
                5_000_000,
                0,
                10_000_000,
                1,
                1_000_000_000
            ),
            8.0
        );
        assert_eq!(
            calculate_duplex_bandwidth_utilization_from_deltas(
                0,
                200_000_000,
                0,
                100_000_000,
                1,
                1_000_000_000
            ),
            100.0
        );
        assert_eq!(
            calculate_duplex_bandwidth_utilization_from_deltas(10, 5, 0, 0, 1, 1_000_000_000),
            0.0
        );
        assert_eq!(calculate_bandwidth_utilization(2, 1), 100.0);
    }

    #[test]
    fn handles_32bit_counter_wrap_and_respects_interface_speed() {
        let prev = u32::MAX as u64 - 50_000_000;
        let current = 75_000_000 - 1;
        // 125_000_000 bytes over 10s = 100 Mbps => 10% on 1Gbps, 100% on 100Mbps
        let util_1g = calculate_bandwidth_utilization_from_delta(prev, current, 10, 1_000_000_000);
        assert!((util_1g - 10.0).abs() < 0.01, "util_1g={util_1g}");
        let util_100m = calculate_bandwidth_utilization_from_delta(prev, current, 10, 100_000_000);
        assert!((util_100m - 100.0).abs() < 0.01, "util_100m={util_100m}");
    }
}
