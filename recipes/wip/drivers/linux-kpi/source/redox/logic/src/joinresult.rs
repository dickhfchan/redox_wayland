//! What wl says about a join attempt (kpi_wl_join_result, its SET_SSID
//! event's status), as the daemon acts on it: keep waiting, carry on to the
//! key handshake, or try again at once instead of waiting out the attempt.

/// include/kpi/wlctl.h: KPI_WL_JOIN_PENDING
const PENDING: i32 = -1;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum JoinResult {
    /// wl has not said yet
    Pending,
    /// Associated; a network with a password still has its handshake to run
    Associated,
    /// The attempt is over; why, for the log and the settings page
    Failed(&'static str),
}

/// Reads a kpi_wl_join_result value (wl's WLC_E_STATUS_*)
pub fn classify(raw: i32) -> JoinResult {
    match raw {
        // 4, WLC_E_STATUS_ABORT: an earlier attempt that this one replaced
        // ended; this one has yet to
        PENDING | 4 => JoinResult::Pending,
        0 => JoinResult::Associated,
        2 => JoinResult::Failed("no answer from the network in time"),
        3 => JoinResult::Failed("the network was not found"),
        _ => JoinResult::Failed("the network refused or the attempt failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_yet_is_pending() {
        assert_eq!(classify(-1), JoinResult::Pending);
    }

    #[test]
    fn an_aborted_earlier_attempt_does_not_fail_the_new_one() {
        // a scan asked for mid-join restarts the join; wl may then report
        // the replaced attempt as aborted after the new one has begun
        assert_eq!(classify(4), JoinResult::Pending);
    }

    #[test]
    fn status_zero_is_associated() {
        assert_eq!(classify(0), JoinResult::Associated);
    }

    #[test]
    fn the_failures_seen_on_the_bcm4360_are_told_apart() {
        // VFIO run 2026-12-19: SET_SSID status 1 after an AUTH or ASSOC
        // timeout, 3 when the join scan missed the network
        let timeout = classify(2);
        let not_found = classify(3);
        let failed = classify(1);
        for r in [timeout, not_found, failed] {
            assert!(matches!(r, JoinResult::Failed(_)));
        }
        assert_ne!(timeout, not_found);
        assert_ne!(not_found, failed);
    }

    #[test]
    fn an_unknown_status_ends_the_attempt() {
        assert!(matches!(classify(99), JoinResult::Failed(_)));
        assert!(matches!(classify(-7), JoinResult::Failed(_)));
    }
}
