import { describe, expect, it } from "vitest";

import { isSecretKey, maskSecretLines, maskSecrets } from "./maskSecrets";

describe("maskSecrets", () => {
  it("masks bearer/basic credentials, keeping the scheme", () => {
    expect(maskSecrets("curl -H 'Authorization: Bearer abcdef1234567890' x")).toBe(
      "curl -H 'Authorization: Bearer ••••' x",
    );
  });

  it("masks secret assignments, keeping the key name and quotes", () => {
    expect(maskSecrets('export OPENAI_API_KEY="sk-whatever-value"')).toBe(
      'export OPENAI_API_KEY="••••"',
    );
    expect(maskSecrets('+  "password": "correct horse battery"')).toBe(
      '+  "password": "••••"',
    );
    expect(maskSecrets("aws_secret_access_key = wJalrXUtnFEMI/K7MDENG")).toBe(
      "aws_secret_access_key = ••••",
    );
  });

  it("masks flag values and URL passwords", () => {
    expect(maskSecrets("deploy --api-key abc123 --region eu")).toBe(
      "deploy --api-key •••• --region eu",
    );
    expect(maskSecrets("git push https://user:p4ss@github.com/o/r.git")).toBe(
      "git push https://user:••••@github.com/o/r.git",
    );
  });

  it("masks bare known credential shapes", () => {
    expect(maskSecrets("token ghp_1234567890abcdefghijklmnopqrstuv end")).toBe(
      "token •••• end",
    );
    expect(maskSecrets("-----BEGIN OPENSSH PRIVATE KEY-----")).toBe("••••");
  });

  it("leaves benign lines byte-identical", () => {
    for (const line of [
      "cargo test --workspace --no-fail-fast",
      "+const tokenCount = messages.length;",
      "+export const MAX_TOKENS = 4096;",
      "the monkey ate a banana",
      "+  keyboard: 'us',",
      "curl https://example.com/health",
    ]) {
      expect(maskSecrets(line)).toBe(line);
    }
  });

  it("masks dotted/bracket keys, query strings and shell separators", () => {
    for (const line of [
      'config.api_key = "hunter2secret"',
      'env["API_KEY"] = "hunter2secret"',
      "curl 'https://api.example.com/v1?api_key=hunter2secret&x=1'",
      "cmd&&API_KEY=hunter2secret run",
      "PGPASSWORD=hunter2secret psql",
      "authorization: bearer abcdef1234567890secret",
      "curl -u admin:hunter2secret https://example.com",
      "+password: correct horse battery staple",
      "+password: 12345678",
    ]) {
      expect(maskSecrets(line)).not.toContain("hunter2secret");
      expect(maskSecrets(line)).not.toContain("abcdef1234567890secret");
      expect(maskSecrets(line)).not.toContain("horse battery");
      expect(maskSecrets(line)).not.toContain("12345678");
    }
  });

  it("masks PEM private-key bodies across lines, not just the header", () => {
    const masked = maskSecretLines([
      "+-----BEGIN OPENSSH PRIVATE KEY-----",
      "+MIIEvQIBADANBgkqhkiG9w0BAQEFAASC",
      "+-----END OPENSSH PRIVATE KEY-----",
      "+const x = 1;",
    ]);
    expect(masked.join("\n")).not.toContain("MIIEvQIBADAN");
    expect(masked[3]).toBe("+const x = 1;");
  });

  it("is idempotent and empty-safe", () => {
    const once = maskSecrets("API_KEY=abc123456");
    expect(maskSecrets(once)).toBe(once);
    expect(maskSecrets("")).toBe("");
  });
});

describe("isSecretKey", () => {
  it("recognises secret keys by segment", () => {
    for (const key of ["API_KEY", "authToken", "password", "aws_secret_access_key", "api-key"]) {
      expect(isSecretKey(key)).toBe(true);
    }
  });

  it("rejects lookalikes", () => {
    for (const key of ["tokenCount", "MAX_TOKENS", "keyboard", "monkey", "author", "key"]) {
      expect(isSecretKey(key)).toBe(false);
    }
  });
});
