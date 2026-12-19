"""Require actual counterexamples for intentionally broken Rust decisions.

Every mutant builds from an isolated copy of the verified core. Command or
tool failures must never be accepted as counterexamples.
"""
import os
import re
from pathlib import Path
import shutil
import subprocess
import tempfile


SUITE = Path(__file__).resolve().parent
ROOT = SUITE.parent
MUTATIONS = {
    "compact_calls_never_skip_registration_or_ownership": [
        ("(inputs, outputs, finalizers) == (0, 0, 0)", "(0, outputs, finalizers) == (0, 0, 0)"),
        ("(inputs, outputs, finalizers) == (0, 0, 0)", "(inputs, 0, finalizers) == (0, 0, 0)"),
        ("(inputs, outputs, finalizers) == (0, 0, 0)", "(inputs, outputs, 0) == (0, 0, 0)"),
        ("!invalid && !enter && !release", "!enter && !release"),
        ("!invalid && !enter && !release", "!invalid && !release"),
        ("!invalid && !enter && !release", "!invalid && !enter"),
    ],
    "sharing_is_decided_by_visibility_and_consumption": [
        ("if !record { Exposure::Skip", "if record { Exposure::Skip"),
        ("else if borrows { Exposure::Share", "else if !borrows { Exposure::Share"),
        ("Exposure::Share } else { Exposure::Copy", "Exposure::Share } else { Exposure::Share"),
    ],
    "asset_hex_accepts_exactly_two_lowercase_digits": [
        ("b'a'..=b'f' => Some(c - b'a' + 10)", "b'a'..=b'f' => Some(c - b'a' + 9)"),
        ("digit(high)? << 4", "digit(high)? << 3"),
        ("b'0'..=b'9' => Some(c - b'0')", "b'0'..=b'8' => Some(c - b'0')"),
    ],
    "catalog_guards_require_all_three_identity_fields": [
        ("actual.0 == expected.0", "true"),
        ("actual.1 == expected.1", "true"),
        ("actual.2 == expected.2", "true"),
    ],
    "an_unconfirmed_constructor_must_be_disconnected": [
        ("launched && (expired || clock_failed)", "expired || clock_failed"),
        ("launched && (expired || clock_failed)", "launched && expired"),
        ("launched && (expired || clock_failed)", "launched && clock_failed"),
    ],
    "admission_returns_the_exact_occupancy_or_nothing": [
        ("then(|| used + incoming)", "then(|| used)"),
        ("fits(used, incoming, bound).then", "fits(used, 0, bound).then"),
    ],
    "pending_limit_charges_queue_and_running_exactly_once": [
        ("fits(queued, running, bound) &&", ""),
        ("fits(queued + running, requested, bound)", "fits(queued, requested, bound)"),
        ("fits(queued + running, requested, bound)", "fits(running, requested, bound)"),
    ],
    "a_selected_group_can_claim_and_release_one_slot": [
        ("local.checked_add(1)", "local.checked_add(0)"),
        ("local.checked_add(1)", "local.checked_add(2)"),
    ],
    "all_mode_visits_every_occurrence_even_after_a_rejection": [
        ("for item in items {", "for item in items.into_iter().rev() {"),
        ("values.push(value);", "values.push(value); } else { break;"),
        ("(values.len()==total).then_some(values)", "Some(values)"),
    ],
    "workers_cannot_reuse_unready_or_stopped_slots": [
        ("(true, _, _) => SlotAction::Reject", "(true, _, _) => SlotAction::Reuse"),
        ("(_, true, _) => SlotAction::Reuse", "(_, true, _) => SlotAction::Create"),
        ("(_, _, true) => SlotAction::Replace", "(_, _, true) => SlotAction::Create"),
    ],
    "retirement_requires_both_handshakes_to_drain": [
        ("orphan || startup", "orphan"),
        ("orphan || startup", "startup"),
        ("orphan || startup", "orphan && startup"),
    ],
    "diagnostic_codes_distinguish_cleanup_runtime_and_domain": [
        ("if dirty {", "if !dirty {"),
        ('runtime.unwrap_or("DOMAIN")', '"DOMAIN"'),
        ('runtime.unwrap_or("DOMAIN")', 'runtime.unwrap_or("RT_000")'),
    ],
    "formatting_budget_never_underflows_and_stops_exactly_at_zero": [
        ("remaining.checked_sub(1)", "remaining.checked_sub(0)"),
        ("remaining.checked_sub(1)", "remaining.checked_sub(2)"),
    ],
    "ownership_and_recovery_safety": [
        ("!terminal && matches!", "terminal && matches!"),
        ("Phase::Open | Phase::Dormant", "Phase::Open"),
        ("phase == Phase::Closing", "phase != Phase::Closing"),
        ("active == 0 && !releasing", "active == 0 || !releasing"),
        ("initialized && !failed_cleanup", "!initialized && !failed_cleanup"),
        ("!failed_cleanup && used < limit", "failed_cleanup && used < limit"),
        ("used < limit", "used <= limit"),
    ],
    "last_lease_only_and_no_reopen_on_failed_release": [
        ("terminal || !reopen || failed", "!reopen || failed"),
        ("terminal || !reopen || failed", "terminal || reopen || failed"),
        ("terminal || !reopen || failed", "terminal || !reopen"),
        ("active == 0 && !releasing", "active == 0 && releasing"),
        ("active == 0 && !releasing", "active == 1 && !releasing"),
    ],
    "warmup_and_calls_require_a_complete_valid_configuration": [
        ("total != 0 && pending != 0", "pending != 0"),
        ("total != 0 && pending != 0", "total != 0"),
        ("groups_ready && deadline != Some(0)", "deadline != Some(0)"),
        ("groups_ready && deadline != Some(0)", "groups_ready"),
    ],
    "source_policy_checks_size_before_integrity_and_preparation": [
        ("if size > bound", "if size >= bound"),
        ("if size > bound", "if false"),
        ("value != digest()", "value == digest()"),
        ("value != digest()", "false"),
    ],
    "admission_matches_unbounded_sum": [
        ("incoming <= bound - used", "incoming < bound - used"),
        ("used <= bound", "used < bound"),
        ("incoming <= bound - used", "incoming <= bound"),
    ],
    "dispatch_preserves_both_limits": [
        ("active < global && local < limit", "active <= global && local < limit"),
        ("active < global && local < limit", "active < global && local <= limit"),
        ("active < global && local < limit", "active < global || local < limit"),
    ],
    "direct_child_routing": [
        ("parent || (previous && !same)", "parent || (previous && same)"),
        ("parent || (previous && !same)", "previous && !same"),
        ("parent || (previous && !same)", "parent || previous"),
    ],
    "first_conflict_wins_and_repeated_definitions_are_valid": [
        ("for (name, key) in children {", "for (name, key) in children.into_iter().skip(1) {"),
        ("return Err(name);", "return Ok(());"),
        ("previous.as_ref() == Some(&key)", "previous.as_ref() != Some(&key)"),
    ],
    "only_unobservable_payloads_can_skip_a_snapshot": [
        ("access == Access::Live || inputs != 0", "inputs != 0"),
        ("access == Access::Live || inputs != 0", "access == Access::Live"),
        ("outputs != 0 || finalizers != 0", "finalizers != 0"),
        ("outputs != 0 || finalizers != 0", "outputs != 0"),
        ("observed || input && history", "observed"),
        ("observed || output && history", "observed"),
        ("observed || !fresh || access != Access::None", "!fresh || access != Access::None"),
        ("observed || !fresh || access != Access::None", "observed || access != Access::None"),
        ("observed || !fresh || access != Access::None", "observed || !fresh"),
        ("observed || !fresh || access != Access::None", "true"),
        ("observed || input && history", "observed || input"),
        ("observed || output && history", "observed || output"),
    ],
    "history_respects_policy": [
        ("tag == 1 || tag == 2", "tag == 1"),
        ("tag == 1 || tag == 2", "tag < 3"),
        ("(tag == 2, tag == 1", "(tag >= 1, tag == 1"),
    ],
    "hook_history_respects_capture_and_isolates_sibling_failures": [
        ("if keep_error { hook.or(current) }", "if !keep_error { hook.or(current) }"),
        ("hook.or(current)", "current.or(hook)"),
        ("hook.or(current)", "hook"),
        ("hook.or(current)", "current"),
    ],
    "typed_recovery_preserves_cleanup_and_translation": [
        ("Ok(value) if !has_cleanup", "Ok(value) if has_cleanup"),
        ("Ok(value) if !has_cleanup", "Ok(value) if true"),
        ("Err(next) => Err(Some(next))", "Err(_) => Err(None)"),
    ],
    "recovery_and_completion": [
        ("failed && !hook_failed", "failed || hook_failed"),
        ("failed && !hook_failed", "failed"),
        ("failures != 0", "failures > 1"),
    ],
    "input_body_recovery_output_order": [
        ("output(result).await", "Ok(result)"),
    ],
    "chain_edges_preserve_values_and_short_circuit": [
        ("next(previous.await?).await", "let _ = previous.await?; std::future::pending().await"),
    ],
    "moving_from_queue_to_running_and_settling_conserves_occupancy": [
        ("count.checked_sub(1)", "count.checked_sub(2)"),
    ],
    "all_finalizers_are_called_and_failures_keep_order": [
        ("for hook in hooks{", "for hook in hooks.into_iter().skip(1){"),
        ("failure(e)", "drop(e)"),
        ("failure(e)", "failure(e);break;"),
    ],
    "aggregation_preserves_prior_failure": [
        ("attach(result.err(),failures)", "attach(None,failures)"),
        ("attach(result.err(),failures)", "attach(result.err(),Vec::new())"),
        ("if cleanup_overrides(failures.len())", "if cleanup_overrides(failures.len()) && result.is_ok()"),
    ],
    "filtering_is_idempotent_and_never_restores_a_registration": [
        ("accepted && !removed", "accepted || !removed"),
        ("accepted && !removed", "!removed"),
    ],
    "only_fresh_occurrences_fit_in_the_plan": [
        ("owner!=split", "owner==split"),
        ("fits(position,1,limit)", "fits(position,0,limit)"),
        ("fits(position,1,limit)", "fits(position,2,limit)"),
    ],
    "dispatch_is_fifo_among_eligible_jobs": [
        ("items.into_iter().position(eligible)", "items.into_iter().skip(1).position(eligible)"),
        ("items.into_iter().position(eligible)", "items.into_iter().take(1).position(eligible)"),
    ],
    "cancellation_never_frees_running_capacity_twice": [
        ("count.checked_sub(1)", "count.checked_sub(0)"),
    ],
    "late_idle_events_cannot_retire_renewed_work": [
        ("expected==current&&active==0", "expected==current||active==0"),
        ("expected==current&&active==0", "active==0"),
        ("expected==current&&active==0", "expected==current"),
    ],
    "repeated_faults_deplete_the_generation_budget": [
        (".then(||used+1)", ".then(||used)"),
        ("may_restart(used,limit,true,cleanup_failed)", "may_restart(used,limit,true,false)"),
    ],
    "declared_guest_failures_are_the_only_reusable_failures": [
        ("Err(combine(fault,release))", "Err(combine(release,fault))"),
        ("Err(combine(fault,release))", "Err(fault)"),
        ("Ok(value)=>Ok(value)", "Ok(value)=>{let _=retire();Ok(value)}"),
    ],
    "reports_account_for_every_omitted_entry": [
        ("total.min(100)", "total.min(101)"),
        ("total.saturating_sub(100)", "total.saturating_sub(99)"),
    ],
    "setup_retries_require_a_clean_replacement_inside_budget": [
        ("if rollback_failed", "if !rollback_failed"),
        ("else if !started", "else if started"),
        ("else if used>=limit", "else if used>limit"),
    ],
    "batch_resolution_preserves_callback_errors_and_stop_precedence": [
        ("(Err(BatchFailure::Callback(error)),_)", "(Err(BatchFailure::Callback(error)),None)"),
    ],
    "shared_context_is_not_a_drain_guarantee": [
        ("linked && parent_drains", "parent_drains"),
        ("linked && parent_drains", "linked"),
        ("linked && parent_drains", "false"),
    ],
    "nested_supervision_reuses_an_existing_task": [
        ("requested && !already_supervised", "requested && already_supervised"),
        ("requested && !already_supervised", "requested"),
    ],
    "stop_signals_before_draining_and_never_reports_a_late_success": [
        ("cancel();", "drop(cancel);"),
        ("resolve_batch(work.await,Some(reason))", "resolve_batch(work.await,None)"),
        ("resolve_batch(work.await,Some(reason))", "Err(reason)"),
    ],
}
DECISIONS = [
    (original, replacement, harness)
    for harness, mutations in MUTATIONS.items()
    for original, replacement in mutations
]


def run():
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        suite = root / "verification"
        suite.mkdir()
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copy2(SUITE / name, suite / name)
        src = root / "convee" / "src"
        for folder in ("proofs", "core"):
            shutil.copytree(ROOT / "convee" / "src" / folder, src / folder)
        source = (ROOT / "convee" / "src" / "core.rs").read_text()
        failures = []
        for original, replacement, harness in DECISIONS:
            # Ignore rustfmt whitespace only when locating this exact expression.
            pattern = r"\s*".join(re.escape(c) for c in original if not c.isspace())
            mutated, matches = re.subn(pattern, replacement, source)
            if matches != 1:
                raise RuntimeError(f"expected one match for {original!r}, got {matches}")
            (src / "core.rs").write_text(mutated)
            cmd = ["cargo", "kani", "--harness", harness, "--output-format", "regular"]
            proc = subprocess.run(
                cmd, cwd=suite, text=True, stderr=subprocess.STDOUT,
                env={**os.environ, "CARGO_TERM_COLOR": "never"},
                stdout=subprocess.PIPE, timeout=120, check=False,
            )
            failed = proc.stdout.partition("Failed Checks:")[2].partition("VERIFICATION:-")[0]
            if (proc.returncode == 0 or "VERIFICATION:- FAILED" not in proc.stdout
                    or harness not in proc.stdout or not failed.strip()
                    or re.search(r"unwinding assertion|unsupported construct|recursion depth", failed, re.I)):
                print(f"Unconfirmed mutant in {harness}: {original} -> {replacement}")
                print(proc.stdout)
                failures.append((original, replacement, harness))
                continue
            print(f"Counterexample confirmed for {harness} changing {original!r} to {replacement!r}", flush=True)
        if failures:
            raise RuntimeError(f"no counterexample for {failures}")
        print(f"All {len(DECISIONS)} mutants produced counterexamples")


if __name__ == "__main__":
    run()
