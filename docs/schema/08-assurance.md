# Assurance: intent checks (#82, schema v35, catalogue v7)
Definitions versioned draft/published/deprecated (published immutable).
Spec: target{selector single|group|site|kind|all,value}, observation{type,provider inventory|command|script,field},
assertion{operator equals|notEquals|contains|gt|gte|lt|lte|exists|absent|matchesBaseline,expected},
freshnessSeconds, severity, phase pre|post|both|any, dependsOn[slug], concurrency{maxParallel,batchSize,failFast}.
RPC: assurance.definition.create/get/list/update/publish/deprecate/export/import, assurance.run, assurance.run.list,
assurance.schedule.create/list/update/sweep. Permissions assurance:read/author/run/admin (+itsm.cmdb:read to run).
Verdict pass/fail/unknown; unknown = stale, dependency not passing, empty targets, unwired provider. Never fake pass.
Workflow action check.run{checkId,version,target?,baseline?,phase?} pinned published; pass completes, fail/unknown fails step.
Schedules: interval, maintenance suppression, alert on fail, sweep runs due (tick wiring pending).
