//! #94 OPA policy module, first slice: embedded Rego evaluation
//! (regorus, pure-Rust OPA policy language interpreter — real
//! Rego, no OPA server/container) at GitOps reconcile/execute.
//!
//! Shadow mode is the default: every decision is logged
//! (gitops_events journal + PR comment) with allow/deny, reasons,
//! policy version and input hash, but nothing is blocked.
//! Enforcement is opt-in (`gitops.policy.set`, spine:admin +
//! confirm:true); in enforce mode a deny — or a policy error —
//! fails closed before any push. Hard safety gates stay in Rust
//! code (SoD state machine, typed Relay ops, canary, kill-switch,
//! rollback, schedule gate); policy can only make rules stricter,
//! never loosen a hard gate. No secrets in policy input: names,
//! IDs and rendered config lines only.
//!
//! The starter bundle below is editable: an admin may store a
//! replacement Rego bundle (settings key `policy.gitops.bundle`,
//! validated by compiling it before save); its version is then
//! `custom-<sha256[..8]>`. Contract: docs/schema/23-gitops-local.md.

use crate::engine::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const POLICY_VERSION: &str = "gitops-starter-v1";
pub const MODE_SHADOW: &str = "shadow";
pub const MODE_ENFORCE: &str = "enforce";
const SETTING_MODE: &str = "policy.gitops.mode";
const SETTING_BUNDLE: &str = "policy.gitops.bundle";

/// Starter policies (#94):
/// 1. VLAN allocation by tag/range: tag `ull` -> VLAN 15 inside
///    user range 10-20, prefix 10.0.15.0/24 (same behaviour as
///    the hard-coded allocation, now editable).
/// 2. Execute only inside the scheduled window (scenario) and
///    blast radius at most 10 targets.
/// 3. Forbidden config lines deny-list over rendered config.
pub const STARTER_REGO: &str = r#"
package molecule.gitops

default allow := false

allow if {
	count(deny) == 0
}

# 1. VLAN allocation by tag/range.
deny contains msg if {
	input.scenario != null
	not allocation_ok
	msg := sprintf("vlan allocation denied: tag %v vlan %v range %v prefix %v (policy: ull -> 15 in 10-20, prefix 10.0.15.0/24)",
		[input.scenario.tag, input.scenario.vlanId, input.scenario.vlanRange, input.scenario.prefix])
}

allocation_ok if {
	input.scenario.tag == "ull"
	input.scenario.vlanId == 15
	input.scenario.vlanRange[0] >= 10
	input.scenario.vlanRange[1] <= 20
	input.scenario.vlanRange[0] <= 15
	input.scenario.vlanRange[1] >= 15
	input.scenario.prefix == "10.0.15.0/24"
}

# 2a. Execute only inside the scheduled window (scenario).
deny contains msg if {
	input.phase == "execute"
	input.scenario != null
	input.nowEpoch < input.scenario.scheduledStartEpoch
	msg := "execute denied: before scheduled window"
}

deny contains msg if {
	input.phase == "execute"
	input.scenario != null
	input.nowEpoch > input.scenario.scheduledEndEpoch
	msg := "execute denied: after scheduled window"
}

# 2b. Blast radius.
deny contains msg if {
	input.targetCount > 10
	msg := sprintf("blast radius denied: %d targets exceeds policy max 10", [input.targetCount])
}

# 3. Forbidden config lines.
deny contains msg if {
	some line in input.configLines
	some bad in ["no aaa", "username ", "snmp-server community", "enable secret", "ip http server", "transport input telnet"]
	contains(lower(line), bad)
	msg := sprintf("forbidden config line denied: %v", [line])
}

# External drivers stay refused (stricter-or-equal restatement of
# the hard gate in gitops.rs; policy cannot loosen it).
deny contains msg if {
	input.driver == "awx-remote"
	msg := "external driver awx-remote denied in local mode"
}

deny contains msg if {
	input.driver == "netbox-writeback"
	msg := "external driver netbox-writeback denied in local mode"
}
"#;

pub fn sha256_hex(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Effective policy configuration: mode (shadow default) and the
/// bundle text (starter unless an admin stored a replacement).
pub struct PolicyConfig {
    pub mode: String,
    pub bundle: String,
    pub version: String,
    pub bundle_hash: String,
}

pub fn config(e: &Engine) -> PolicyConfig {
    let mode = Engine::get_setting(&e.conn, SETTING_MODE)
        .ok().flatten()
        .filter(|m| m == MODE_ENFORCE)
        .map(|_| MODE_ENFORCE.to_string())
        .unwrap_or_else(|| MODE_SHADOW.to_string());
    let custom = Engine::get_setting(&e.conn, SETTING_BUNDLE)
        .ok().flatten()
        .filter(|b| !b.trim().is_empty());
    match custom {
        Some(bundle) => {
            let bundle_hash = sha256_hex(&bundle);
            PolicyConfig {
                mode,
                version: format!("custom-{}", &bundle_hash[..8]),
                bundle,
                bundle_hash,
            }
        }
        None => PolicyConfig {
            mode,
            bundle: STARTER_REGO.to_string(),
            version: POLICY_VERSION.to_string(),
            bundle_hash: sha256_hex(STARTER_REGO),
        },
    }
}

/// One policy decision. `error` is Some when the bundle failed to
/// compile/evaluate; that is a deny (fail closed in enforce mode,
/// logged in shadow mode), never an allow.
#[derive(Debug, Clone)]
pub struct Decision {
    pub allow: bool,
    pub reasons: Vec<String>,
    pub error: Option<String>,
}

impl Decision {
    pub fn to_json(&self, cfg: &PolicyConfig, phase: &str, input: &Value) -> Value {
        json!({
            "engine": "regorus (embedded Rego/OPA policy language)",
            "phase": phase,
            "mode": cfg.mode,
            "enforced": cfg.mode == MODE_ENFORCE,
            "allow": self.allow,
            "reasons": self.reasons,
            "error": self.error,
            "policyVersion": cfg.version,
            "bundleHash": cfg.bundle_hash,
            "inputHash": sha256_hex(&input.to_string()),
        })
    }
    pub fn summary(&self, cfg: &PolicyConfig, phase: &str) -> String {
        let verdict = if self.allow { "allow" } else { "DENY" };
        let reasons = if self.reasons.is_empty() {
            "no deny rules matched".to_string()
        } else {
            self.reasons.join("; ")
        };
        format!(
            "Policy ({phase}, {} mode, {}): {verdict} — {reasons}{}",
            cfg.mode,
            cfg.version,
            if cfg.mode == MODE_SHADOW && !self.allow {
                " [shadow: logged only, not blocked]"
            } else {
                ""
            }
        )
    }
}

/// Evaluate a Rego bundle against `input`. The bundle must define
/// `package molecule.gitops` with `allow` (bool) and `deny`
/// (set of reason strings); anything else is a policy error.
pub fn evaluate(bundle: &str, input: &Value) -> Decision {
    let run = || -> Result<Decision, String> {
        let mut engine = regorus::Engine::new();
        engine
            .add_policy("molecule-gitops.rego".to_string(), bundle.to_string())
            .map_err(|err| format!("policy bundle does not compile: {err}"))?;
        engine.set_input(
            regorus::Value::from_json_str(&input.to_string())
                .map_err(|err| format!("policy input invalid: {err}"))?,
        );
        let allow = engine
            .eval_rule("data.molecule.gitops.allow".to_string())
            .map_err(|err| format!("policy evaluation failed: {err}"))?;
        let deny = engine
            .eval_rule("data.molecule.gitops.deny".to_string())
            .map_err(|err| format!("policy evaluation failed: {err}"))?;
        let allow = match allow {
            regorus::Value::Bool(b) => b,
            other => {
                return Err(format!(
                    "policy allow must be a boolean, got {other:?}"
                ))
            }
        };
        let mut reasons: Vec<String> = match deny {
            regorus::Value::Set(items) => items
                .iter()
                .map(|v| match v {
                    regorus::Value::String(s) => s.to_string(),
                    other => format!("{other:?}"),
                })
                .collect(),
            regorus::Value::Undefined => Vec::new(),
            other => {
                return Err(format!(
                    "policy deny must be a set of strings, got {other:?}"
                ))
            }
        };
        reasons.sort();
        // A deny reason always wins over allow=true: policy can
        // only make rules stricter, and a bundle that both allows
        // and denies is treated as deny.
        Ok(Decision {
            allow: allow && reasons.is_empty(),
            reasons,
            error: None,
        })
    };
    match run() {
        Ok(d) => d,
        Err(err) => Decision {
            allow: false,
            reasons: vec![err.clone()],
            error: Some(err),
        },
    }
}

/// Gate a decision by mode: shadow never blocks; enforce blocks
/// on deny or policy error (fail closed).
pub fn gate(cfg: &PolicyConfig, decision: &Decision) -> Result<(), String> {
    if cfg.mode == MODE_ENFORCE && !decision.allow {
        Err(format!(
            "policy denied (enforce mode, {}): {}",
            cfg.version,
            decision.reasons.join("; ")
        ))
    } else {
        Ok(())
    }
}

/// Validate a candidate bundle before storing it: it must compile
/// and evaluate against a minimal input.
pub fn validate_bundle(bundle: &str) -> Result<(), String> {
    if bundle.len() > 64 * 1024 {
        return Err("policy bundle too large (max 64 KiB)".into());
    }
    let probe = json!({"phase":"reconcile","driver":"noop","targetCount":1,
        "targets":[],"scenario":null,"configLines":[],"nowEpoch":0});
    let d = evaluate(bundle, &probe);
    match d.error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

pub fn set_config(
    e: &Engine,
    mode: Option<&str>,
    bundle: Option<Option<&str>>,
) -> Result<PolicyConfig, String> {
    if let Some(mode) = mode {
        if mode != MODE_SHADOW && mode != MODE_ENFORCE {
            return Err("policy mode must be shadow|enforce".into());
        }
        Engine::set_setting(&e.conn, SETTING_MODE, mode)
            .map_err(|err| err.to_string())?;
    }
    if let Some(bundle) = bundle {
        match bundle {
            Some(text) => {
                validate_bundle(text)?;
                Engine::set_setting(&e.conn, SETTING_BUNDLE, text)
                    .map_err(|err| err.to_string())?;
            }
            None => {
                // Reset to the starter bundle.
                Engine::set_setting(&e.conn, SETTING_BUNDLE, "")
                    .map_err(|err| err.to_string())?;
            }
        }
    }
    Ok(config(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scenario_input(phase: &str) -> Value {
        json!({"phase":phase,"driver":"relay-apply","targetCount":1,
            "targets":["switch01"],"nowEpoch":1_500,
            "scenario":{"device":"switch01","tag":"ull","vlanId":15,
                "vlanRange":[10,20],"prefix":"10.0.15.0/24",
                "scheduledStartEpoch":1_000,"scheduledEndEpoch":2_000},
            "configLines":["vlan 15"," name user-vlan-15-ull",
                "interface Vlan15"," ip address 10.0.15.1 255.255.255.0"]})
    }

    #[test]
    fn starter_allows_ull_vlan15_in_window() {
        for phase in ["reconcile", "execute"] {
            let d = evaluate(STARTER_REGO, &scenario_input(phase));
            assert!(d.allow, "{phase}: {:?}", d.reasons);
            assert!(d.error.is_none());
        }
        // Plain intent, no scenario.
        let d = evaluate(STARTER_REGO, &json!({"phase":"execute",
            "driver":"noop","targetCount":2,"targets":["sw1","sw2"],
            "scenario":null,"configLines":[],"nowEpoch":0}));
        assert!(d.allow, "{:?}", d.reasons);
    }

    #[test]
    fn starter_denies_bad_allocation() {
        let mut input = scenario_input("reconcile");
        input["scenario"]["vlanId"] = json!(16);
        let d = evaluate(STARTER_REGO, &input);
        assert!(!d.allow);
        assert!(d.reasons.iter().any(|r| r.contains("allocation")), "{:?}", d.reasons);
        let mut input = scenario_input("reconcile");
        input["scenario"]["tag"] = json!("other");
        assert!(!evaluate(STARTER_REGO, &input).allow);
    }

    #[test]
    fn starter_denies_outside_window_and_blast_radius() {
        let mut input = scenario_input("execute");
        input["nowEpoch"] = json!(500);
        let d = evaluate(STARTER_REGO, &input);
        assert!(!d.allow && d.reasons.iter().any(|r| r.contains("before scheduled")));
        input["nowEpoch"] = json!(2_500);
        let d = evaluate(STARTER_REGO, &input);
        assert!(!d.allow && d.reasons.iter().any(|r| r.contains("after scheduled")));
        // Reconcile phase is not window-gated.
        input["phase"] = json!("reconcile");
        assert!(evaluate(STARTER_REGO, &input).allow);
        let mut input = scenario_input("execute");
        input["targetCount"] = json!(11);
        let d = evaluate(STARTER_REGO, &input);
        assert!(!d.allow && d.reasons.iter().any(|r| r.contains("blast radius")));
    }

    #[test]
    fn starter_denies_forbidden_config_lines() {
        let mut input = scenario_input("execute");
        input["configLines"] = json!(["vlan 15", "snmp-server community public RO"]);
        let d = evaluate(STARTER_REGO, &input);
        assert!(!d.allow && d.reasons.iter().any(|r| r.contains("forbidden")));
    }

    #[test]
    fn broken_bundle_is_policy_error_deny() {
        let d = evaluate("package molecule.gitops\nallow if {", &scenario_input("execute"));
        assert!(!d.allow);
        assert!(d.error.is_some());
        assert!(validate_bundle("not rego at all {{{").is_err());
        assert!(validate_bundle(STARTER_REGO).is_ok());
    }

    #[test]
    fn shadow_never_blocks_enforce_fails_closed() {
        let deny = Decision { allow: false, reasons: vec!["no".into()], error: None };
        let err = Decision {
            allow: false,
            reasons: vec!["boom".into()],
            error: Some("boom".into()),
        };
        let allow = Decision { allow: true, reasons: vec![], error: None };
        for (mode, decision, blocked) in [
            (MODE_SHADOW, &deny, false),
            (MODE_SHADOW, &err, false),
            (MODE_ENFORCE, &deny, true),
            (MODE_ENFORCE, &err, true),
            (MODE_ENFORCE, &allow, false),
        ] {
            let cfg = PolicyConfig {
                mode: mode.into(),
                bundle: STARTER_REGO.into(),
                version: POLICY_VERSION.into(),
                bundle_hash: sha256_hex(STARTER_REGO),
            };
            assert_eq!(gate(&cfg, decision).is_err(), blocked, "{mode}");
        }
    }
}
