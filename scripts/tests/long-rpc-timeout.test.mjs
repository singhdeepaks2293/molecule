// Regression: gitops.execute returned 502 at the generic 20s RPC
// timeout while completing server-side. Long methods must keep
// their extended budgets in web-server.
import { readFileSync } from "node:fs";
import assert from "node:assert";
const src = readFileSync(new URL("../web-server.mjs", import.meta.url), "utf8");
assert.match(src, /"gitops\.execute": 1_800_000/);
assert.match(src, /rpcTimeoutMs\(body\.method\)/);
assert.match(src, /const RPC_TIMEOUT_MS = 20_000;/);
console.log("long-rpc-timeout ok");
