"""Run named, bounded regressions in the isolated container. Never log peer data."""

import argparse
import subprocess
import time


SERVICE = "ncmesh service::tests::"
STREAM = "ncmesh stream::tests::"
STORE = "ncmesh store::tests::"
RELAY = "mesh_relay tests::"
FED = "mesh_relay federation::routing_tests::"
GO = "meshgo-tests "

# Each row starts with the reported case, followed by related failure modes.
CASES = {
    ("observers", 7): [
        SERVICE + "stalled_events_preserve_lifecycle_and_command_progress",
        SERVICE + "stalled_observer_orders_closes_without_blocking_commands",
        SERVICE + "stalled_observer_does_not_stop_a_second_peer",
        SERVICE + "observer_overflow_ends_an_ordered_prefix_without_stopping_service",
        STREAM + "peer_events_survive_a_full_raw_message_queue",
    ],
    ("discovery", 8): [
        SERVICE + "discovery_backoff_and_nonce_matching",
        SERVICE + "pending_capacity_does_not_spend_a_skipped_relays_retry",
        SERVICE + "idle_registration_retries_only_unanswered_relays_once",
        GO + "TestDiscoveryPreservesProbeDeadline",
    ],
    ("enrollment", 9): [
        SERVICE + "enrollment_retries_after_invalid_assembly_and_full_capacity",
        GO + "TestWrongInviteDoesNotConsumeToken",
        "relay_node three_relay_mixed_udp_and_tcp_trunk_invite_enrollment_and_stream_mux",
    ],
    ("shutdown", 10): [
        STREAM + "graceful_shutdown_delivers_tail_before_mux_stops",
        STREAM + "lossy_and_reordered_udp_link_recovers_200k_stream_via_sack_and_rto",
        "reconnect live_tcp_stream_survives_network_changes",
    ],
    ("flow-control", 11): [
        STREAM + "mux_commits_once_per_accepted_batch_and_keeps_eof_final",
        STREAM + "equal_ack_window_updates_follow_authenticated_record_order",
        GO + "TestEqualACKRecordOrder",
    ],
    ("storage", 12): [
        STORE + "concurrent_stores_publish_one_complete_seed",
        STORE + "failed_publication_leaves_no_seed_and_invalid_seed_is_preserved",
        GO + "TestConcurrentSeedPublication",
        "ncmesh tests::check_ffi_layouts",
        "ncmesh protobuf::tests::oversized_repeated_fields_fail_before_encoding",
        "ncmesh tests::hub_growth_preserves_peer_indices_and_floors",
    ],
    ("trunks", 13): [
        FED + "trunk_envelopes_authenticate_before_reassembly_and_fit_the_mtu",
        "ncmesh tests::charging_two_frames_is_atomic_at_each_limit",
        "ncmesh tests::trunk_budgets_limit_each_neighbor_and_share_global_counters",
        RELAY + "split_frames_need_two_queue_slots",
        FED + "reverse_bridge_allowance_recovers_on_expiry",
    ],
    ("rekey", 14): [
        FED + "rekey_preserves_old_duplicates_and_independent_progress",
        FED + "exhausted_sequence_leaves_replay_state_intact",
        FED + "replay_ring_matches_a_sliding_set_across_wraps_and_jumps",
        FED + "endpoint_replacement_and_fresh_udp_preference_agree_on_both_sides",
    ],
    ("federation", 15): [
        FED + "handshake_limits_preserve_pending_work_and_consume_each_attempt_once",
        FED + "loopback_relays_share_handshake_work_but_keep_distinct_routes",
        FED + "pending_keys_need_signed_state_and_both_indexes_expire",
        FED + "gossip_filters_each_transport_and_expires_unreachable_targets",
        FED + "cached_and_fresh_presence_replies_share_fair_budgets_and_recover",
        FED + "presence_refresh_is_bounded_and_advances_under_churn",
        RELAY + "table_counts_refresh_on_maintenance_even_with_logging_disabled",
    ],
    ("workers", 16): [
        STREAM + "accept_backoff_is_bounded_and_fatal_errors_propagate",
        RELAY + "writer_error_closes_reader_and_releases_permits",
        RELAY + "connector_abort_drops_the_reader",
        RELAY + "relay_shutdown_joins_idle_clients",
        "exit_after_messages receive_only_goal_exits_while_sender_keeps_sending",
        GO + "TestSilentTCPRelay",
    ],
}


def run_case(case):
    binary, name = case.split()
    if binary == "meshgo-tests":
        args = ["-test.v", "-test.run", f"^{name}$"]
        success = f"--- PASS: {name} "
    else:
        args = ["--exact", name, "--format", "pretty"]
        success = f"test {name} ... ok"
    try:
        result = subprocess.run(
            [binary, *args], stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, errors="replace", timeout=45, check=False,
        )
    except subprocess.TimeoutExpired:
        return "TIMEOUT"
    # Both harnesses exit successfully on an empty filter. Require an actual pass.
    if result.returncode:
        return "FAIL"
    return "PASS" if success in result.stdout else "MISSING OR SKIPPED"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--validate", action="store_true")
    parser.add_argument("behaviors")
    args = parser.parse_args()
    choices = {label: key for key in CASES for label in (key[0], str(key[1]))}
    if args.behaviors == "all":
        selected = CASES
    else:
        try:
            selected = dict.fromkeys(choices[key] for key in args.behaviors.split(","))
        except KeyError:
            parser.error("select all, issue numbers 7–16 or " + ", ".join(name for name, _ in CASES))
    if args.validate:
        return
    failed = total = 0
    for behavior, issue in selected:
        for case in CASES[behavior, issue]:
            start = time.monotonic()
            status = run_case(case)
            total += 1
            failed += status != "PASS"
            print(f"{behavior} #{issue} {status} {case} ({time.monotonic() - start:.2f}s)", flush=True)
    print(f"{len(selected)} behaviors, {total - failed}/{total} cases passed")
    raise SystemExit(int(failed != 0))


if __name__ == "__main__":
    main()
