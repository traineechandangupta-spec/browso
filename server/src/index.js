const MAX_BODY_BYTES = 8192;
const DEFAULT_TOKEN_URL = "https://oauth2.googleapis.com/token";
const LOOPBACK_RE = /^http:\/\/127\.0\.0\.1:\d{1,5}(\/.*)?$/;

function json(body, status) {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "x-content-type-options": "nosniff",
      "cache-control": "no-store",
    },
  });
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.pathname !== "/token") return json({ error: "not_found" }, 404);
    if (request.method !== "POST") return json({ error: "method_not_allowed" }, 405);
    if (!env.GOOGLE_CLIENT_ID || !env.GOOGLE_CLIENT_SECRET) {
      return json({ error: "oauth_not_configured" }, 503);
    }

    const raw = await request.text();
    if (new TextEncoder().encode(raw).length > MAX_BODY_BYTES) {
      return json({ error: "payload_too_large" }, 413);
    }

    const params = new URLSearchParams(raw);
    const grantType = params.get("grant_type");
    const forward = new URLSearchParams();
    forward.set("client_id", env.GOOGLE_CLIENT_ID);
    forward.set("client_secret", env.GOOGLE_CLIENT_SECRET);

    if (grantType === "authorization_code") {
      const code = params.get("code") || "";
      const redirect = params.get("redirect_uri") || "";
      const verifier = params.get("code_verifier") || "";
      if (!code || !LOOPBACK_RE.test(redirect) || verifier.length < 43 || verifier.length > 128) {
        return json({ error: "invalid_request" }, 400);
      }
      forward.set("grant_type", "authorization_code");
      forward.set("code", code);
      forward.set("redirect_uri", redirect);
      forward.set("code_verifier", verifier);
    } else if (grantType === "refresh_token") {
      const rt = params.get("refresh_token") || "";
      if (!rt) return json({ error: "invalid_request" }, 400);
      forward.set("grant_type", "refresh_token");
      forward.set("refresh_token", rt);
    } else {
      return json({ error: "unsupported_grant_type" }, 400);
    }

    const fetcher = env.FETCH || fetch;
    try {
      const upstream = await fetcher(env.TOKEN_URL || DEFAULT_TOKEN_URL, {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: forward.toString(),
      });
      const data = await upstream.json();
      if (!upstream.ok) return json({ error: data.error || "upstream_error" }, upstream.status);
      return json(data, 200);
    } catch {
      return json({ error: "bad_gateway" }, 502);
    }
  },
};
