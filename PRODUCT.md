# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users
Network engineers and NetDevOps engineers who operate and change production networks. They work at a desk, usually on Linux, often inside a planned change window, and they need to see the state of a change, an approval, or a device at a glance and act on it without guessing. A second audience is the approver (a team lead or change manager) who reviews a proposed change and decides whether it may run. Solo use is real; team use with roles and separation of duties is the design target.

## Product Purpose
Molecule is a local-first network change orchestrator. It turns network changes into governed, verifiable work: a change is proposed, approved by the right people, executed against real devices, verified by pre- and post-checks, and recorded in an audit trail. It exists so a network engineer can automate changes without losing control of them — every execution is traceable to a proposal, an approval, and a verification result. Success means a change lands exactly as approved, or is rolled back and the failure is visible, never silently declared successful because a command completed.

## Positioning
Local-first governed automation. Molecule runs entirely on the operator's own machine — no cloud account, no subscription, no external service in the loop. The Rust engine is the single authority for state, approvals, and audit; the UI presents and the Relay executes, neither invents. What a neighbouring tool cannot truthfully copy is this combination: real device execution (through AWX/Ansible) with workflow governance (approvals, checks, rollback) and a complete audit record, all without leaving the local machine.

## Operating Context
The operator works in planned change windows, often at night, against Cisco IOS-XE, Arista EOS, and FortiOS devices. Changes follow ITSM practice: incidents, problems, requests, a service catalog, a CMDB, and a change calendar. Device access goes through AWX/Ansible as the exclusive production device-access layer; a lab-only Nornir worker exists for testing. The app is Linux-only and ships as an Electron desktop app (React frontend, Rust engine, SQLite database).

## Capabilities and Constraints
Confirmed capabilities: AAA (users, roles, MFA, TACACS+/RADIUS servers and policies, sessions, audit logs, security events); ITSM (changes with approvals and templates, incidents, problems, requests, service catalog, CMDB, knowledge base, SLA); Automation Studio (versioned multi-step workflows, runs, Relay dispatch, pre/post check packs, event outbox); search (full-text plus Elasticsearch); decision intelligence and automation rules.
Constraints: Linux-only. Local SQLite storage. The engine enforces permissions; the UI only presents them. Workflows never approve themselves — approval happens outside the workflow, before it runs. A workflow never verifies a change it executed. Simulated or emulated behaviour must be labelled as such, never presented as real.
Open decisions: whether Light theme is a supported theme (only Dark has been audited); whether the product is offered commercially or is an internal tool (no pricing, customers, or licensing facts are established — do not invent them).

## Brand Commitments
Name: Molecule. Subtitle in the product shell: "Network Orchestration". The shell footer states "Local-first · No cloud required" — that is a product commitment, not decoration. No third-party trademarks are used in the interface. The product mark is a geometric node glyph; it is the only logo asset.

## Evidence on Hand
The product itself, in this repository: 59 renderer pages, a working Rust engine, seed workflows, check packs, and real audit data in the sandbox. No customer testimonials, case studies, press, or pricing exist in the repository — future work must not fabricate them.

## Product Principles
1. Local-first and honest: the tool runs on the operator's machine and never presents simulated, emulated, or unavailable behaviour as real.
2. Governance before execution: nothing runs without the approval it needs, and nothing is declared successful without verification.
3. The engine is the authority: state, permissions, and audit live in Rust; the UI presents, it does not decide.
4. One definition, one catalogue: a workflow, a check, and an action mean the same thing everywhere they appear.
5. Readable under pressure: the interface must be scannable in a change window, at night, by a tired engineer — contrast and hierarchy are safety features, not polish.

## Accessibility & Inclusion
WCAG AA is the required standard: normal text at least 4.5:1, large text at least 3:1. Full keyboard operation with a visible focus indicator. The interface is a dense desktop console; touch and small-screen use are robustness goals, not the primary target.
