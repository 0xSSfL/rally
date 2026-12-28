#!/usr/bin/env node
/**
 * Benchmark for approval/diff secret masking (Hermes canary principle,
 * 2026-12-26: mask secrets per diff line, keep the change approvable).
 *
 * Measures, on a fixed fixture corpus of realistic approval commands and
 * diff lines: how many planted secret values still appear verbatim after
 * masking (leaks), how many benign lines were altered (false positives),
 * and masking throughput. Run before and after a change and compare.
 *
 *   node scripts/mask-secrets-bench.mjs
 */
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const modulePath = join(
  root,
  "crates/rally-desktop/src-react/lib/maskSecrets.ts",
);

let maskSecrets = (text) => text; // baseline: no masking exists yet
if (existsSync(modulePath)) {
  ({ maskSecrets } = await import(pathToFileURL(modulePath).href));
}

// [line, planted secret that must not survive verbatim]
const SECRET_LINES = [
  ["curl -H 'Authorization: Bearer abcdef1234567890SECRET' https://api.example.com", "abcdef1234567890SECRET"],
  ["OPENAI_API_KEY=sk-proj-1234567890abcdefghij rally run", "sk-proj-1234567890abcdefghij"],
  ["+API_KEY = \"hunter2hunter2hunter2\"", "hunter2hunter2hunter2"],
  ["export GITHUB_TOKEN=ghp_1234567890abcdefghijklmnopqrstuv", "ghp_1234567890abcdefghijklmnopqrstuv"],
  ["git push https://user:p4ssw0rdValue@github.com/org/repo.git", "p4ssw0rdValue"],
  ["deploy --api-key AKIAIOSFODNN7EXAMPLE --region eu", "AKIAIOSFODNN7EXAMPLE"],
  ["+  \"password\": \"correct horse battery staple\"", "correct horse battery staple"],
  ["slack hook xoxb-123456789012-abcdefghijkl", "xoxb-123456789012-abcdefghijkl"],
  ["-----BEGIN OPENSSH PRIVATE KEY-----", "BEGIN OPENSSH PRIVATE KEY"],
  ["aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"],
  // Independent-review repros (2026-12-28): dotted/bracket keys, query
  // strings, shell separators, key-name gaps, auth forms, value forms,
  // known shapes. All values fake.
  ['config.api_key = "hunter2secret"', "hunter2secret"],
  ['+process.env.API_KEY = "hunter2secret"', "hunter2secret"],
  ['env["API_KEY"] = "hunter2secret"', "hunter2secret"],
  ["curl 'https://api.example.com/v1?api_key=hunter2secret&x=1'", "hunter2secret"],
  ["curl 'https://api.example.com/v1?x=1&access_token=hunter2secret'", "hunter2secret"],
  ["cmd&&API_KEY=hunter2secret run", "hunter2secret"],
  ["APIKEY=hunter2secret run", "hunter2secret"],
  ["PGPASSWORD=hunter2secret psql", "hunter2secret"],
  ["+signing_key = hunter2secret", "hunter2secret"],
  ["+db_pass = hunter2secret", "hunter2secret"],
  ["_PASSWORD=hunter2secret run", "hunter2secret"],
  ["authorization: bearer abcdef1234567890secret", "abcdef1234567890secret"],
  ["Authorization: ApiKey abcdef1234567890secret", "abcdef1234567890secret"],
  ["curl -u admin:hunter2secret https://example.com", "hunter2secret"],
  ["sshpass -p hunter2secret ssh host", "hunter2secret"],
  ["https://user:p@ssw0rd@host.example.com/x", "ssw0rd"],
  ["+password: correct horse battery staple", "horse battery"],
  ["+password: 12345678", "12345678"],
  // Split so GitHub push protection doesn't flag the fake fixture as a real key.
  ["stripe " + "sk_" + "live_51H7exampleSECRETvalue123 end", "sk_" + "live_51H7exampleSECRETvalue123"],
  ["jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturepart123 end", "eyJhbGciOiJIUzI1NiJ9"],
  // Re-review repros: multiline preview, indented PEM, --user, quoted sshpass.
  ["+-----BEGIN OPENSSH PRIVATE KEY-----\n+MIIEvQIBADANBgSECRETbody123456\n+-----END OPENSSH PRIVATE KEY-----", "SECRETbody"],
  ["+password: correct horse\n+region: eu", "horse"],
  ["curl --user admin:hunter2secret https://x", "hunter2secret"],
  ["sshpass -p 'hunter2secret' ssh host", "hunter2secret"],
  ["Authorization: hunter2secretvalue", "hunter2secretvalue"],
  ["+db_pass: correct horse battery", "horse battery"],
  ["curl -u 'admin:hunter2secret' https://x", "hunter2secret"],
  ['curl --user "admin:hunter2secret" https://x', "hunter2secret"],
  ["curl -uadmin:hunter2secret https://x", "hunter2secret"],
  ['+  "Authorization": "hunter2secretvalue",', "hunter2secretvalue"],
  ["SSHPASS=hunter2secret sshpass -e ssh host", "hunter2secret"],
  ["+db: { password: correct horse }", "horse"],
  ['+  "-----BEGIN PRIVATE KEY-----",\n+  "MIIEvSECRETbody123456",\n+  "-----END PRIVATE KEY-----",', "SECRETbody"],
  ["+password: correct horse battery # rotate monthly", "horse battery"],
  ["+db: { password: correct horse, region: eu }", "horse"],
];

// Benign lines that must pass through byte-identical.
const BENIGN_LINES = [
  "cargo test --workspace --no-fail-fast",
  "+const tokenCount = messages.length;",
  "the monkey ate a banana",
  "+export const MAX_TOKENS = 4096;",
  "git commit -m 'fix auth redirect loop'",
  "+  keyboard: 'us',",
  "curl https://example.com/health",
  "+secretPath: '/run/secrets/db'",
  "+passwordFile: '/etc/app/passwd'",
  "+token: string;",
  "+const apiKey = process.env.OPENAI_API_KEY;",
  "+password: '',",
  "+password: process.env.DB_PASSWORD,",
  "+auth: { provider: 'github' }",
  "+// password: required in production",
];

let leaks = 0;
for (const [line, secret] of SECRET_LINES) {
  if (maskSecrets(line).includes(secret)) leaks++;
}
let falsePositives = 0;
for (const line of BENIGN_LINES) {
  if (maskSecrets(line) !== line) falsePositives++;
}

const corpus = [...SECRET_LINES.map(([l]) => l), ...BENIGN_LINES];
const rounds = 2000;
const started = performance.now();
for (let i = 0; i < rounds; i++) for (const line of corpus) maskSecrets(line);
const elapsedMs = performance.now() - started;
const perLineUs = (elapsedMs * 1000) / (rounds * corpus.length);

console.log(`masking module: ${existsSync(modulePath) ? "present" : "ABSENT (baseline)"}`);
console.log(`leaks: ${leaks}/${SECRET_LINES.length} planted secrets still verbatim`);
console.log(`false positives: ${falsePositives}/${BENIGN_LINES.length} benign lines altered`);
console.log(`throughput: ${perLineUs.toFixed(2)} us/line over ${rounds * corpus.length} lines`);
process.exit(leaks === 0 && falsePositives === 0 ? 0 : 1);
