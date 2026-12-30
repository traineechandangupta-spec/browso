import assert from "node:assert/strict";
import worker from "./src/index.js";

const baseEnv = {
  GOOGLE_CLIENT_ID: "test-client",
  GOOGLE_CLIENT_SECRET: "test-secret",
  FETCH: async () => new Response(JSON.stringify({ access_token: "ok", expires_in: 3600 }), { status: 200 }),
};

// 1. Unknown path -> 404
{
  const res = await worker.fetch(new Request("https://w.test/other", { method: "POST" }), baseEnv);
  assert.equal(res.status, 404);
  assert.equal(res.headers.get("x-content-type-options"), "nosniff");
  assert.equal(res.headers.get("cache-control"), "no-store");
}

// 2. Rejects non-loopback redirect
{
  const body = new URLSearchParams({
    grant_type: "authorization_code",
    code: "abc",
    redirect_uri: "https://evil.example/cb",
    code_verifier: "v".repeat(64),
  }).toString();
  const res = await worker.fetch(new Request("https://w.test/token", { method: "POST", body }), baseEnv);
  assert.equal(res.status, 400);
}

// 3. Accepts valid PKCE loopback
{
  const body = new URLSearchParams({
    grant_type: "authorization_code",
    code: "abc",
    redirect_uri: "http://127.0.0.1:43210/callback",
    code_verifier: "v".repeat(64),
  }).toString();
  const res = await worker.fetch(new Request("https://w.test/token", { method: "POST", body }), baseEnv);
  assert.equal(res.status, 200);
  const data = await res.json();
  assert.equal(data.access_token, "ok");
}

// 4. Rejects oversized body (>8192 bytes)
{
  const res = await worker.fetch(new Request("https://w.test/token", { method: "POST", body: "a".repeat(9000) }), baseEnv);
  assert.equal(res.status, 413);
}

// 5. Missing secrets -> 503
{
  const res = await worker.fetch(new Request("https://w.test/token", { method: "POST", body: "" }), {});
  assert.equal(res.status, 503);
}

console.log("All 5 Browso OAuth Worker tests passed!");
