import { describe, expect, it } from "vitest";

import {
  buildAnswer,
  emptyFieldValue,
  hasSecretField,
  isSecretField,
  normalizeQuestions,
  type PendingQuestion,
} from "./questions";

const rawForm = {
  id: "frm_1",
  sessionID: "ses_1",
  title: "Questions",
  metadata: { kind: "question" },
  fields: [
    {
      key: "q0",
      title: "Region",
      description: "Which region should this deploy to?",
      type: "string",
      options: [
        { value: "eu", label: "eu", description: "Frankfurt" },
        { value: "us", label: "us" },
      ],
      custom: true,
    },
    {
      key: "q1",
      title: "Token",
      description: "Paste the API token",
      type: "string",
      options: [{ value: "leak", label: "leak" }],
      custom: true,
      secret: true,
    },
    {
      key: "q2",
      title: "Features",
      description: "Enable which?",
      type: "multiselect",
      required: true,
      options: [{ value: "a", label: "a" }],
      custom: true,
    },
  ],
};

describe("normalizeQuestions", () => {
  it("normalizes fields and strips options from secret fields", () => {
    const [question] = normalizeQuestions([rawForm]);
    expect(question.id).toBe("frm_1");
    expect(question.kind).toBe("question");
    expect(question.fields[0].options).toHaveLength(2);
    expect(question.fields[1].secret).toBe(true);
    expect(question.fields[1].options).toEqual([]);
    expect(hasSecretField(question)).toBe(true);
  });

  it("drops forms with unrenderable fields instead of half-answering", () => {
    const external = {
      ...rawForm,
      fields: [{ key: "q0", type: "external", url: "https://example.com" }],
    };
    expect(normalizeQuestions([external])).toEqual([]);
    expect(normalizeQuestions([{ id: "frm_x" }])).toEqual([]);
    expect(normalizeQuestions("nope")).toEqual([]);
  });

  it("secret detection is explicit only, never a title guess", () => {
    expect(isSecretField({ secret: true })).toBe(true);
    expect(isSecretField({ format: "password" })).toBe(true);
    expect(isSecretField({ title: "Password", type: "string" })).toBe(false);
    expect(isSecretField({ hidden: true })).toBe(false);
  });
});

describe("buildAnswer", () => {
  const [question] = normalizeQuestions([rawForm]) as [PendingQuestion];

  it("builds string, secret and multiselect answers; custom text wins", () => {
    const result = buildAnswer(question.fields, {
      q0: { selected: ["eu"], custom: "ma-casablanca" },
      q1: { selected: [], custom: "sk-live-123" },
      q2: { selected: ["a"], custom: "b" },
    });
    expect(result).toEqual({
      ok: true,
      answer: { q0: "ma-casablanca", q1: "sk-live-123", q2: ["a", "b"] },
    });
  });

  it("reports missing required fields and omits unanswered optional ones", () => {
    const result = buildAnswer(question.fields, {
      q0: emptyFieldValue(),
      q1: emptyFieldValue(),
      q2: emptyFieldValue(),
    });
    expect(result).toEqual({ ok: false, missing: ["q2"] });
  });

  it("trims custom text and does not duplicate a multiselect entry", () => {
    const result = buildAnswer(question.fields, {
      q2: { selected: ["a"], custom: "  a  " },
    });
    expect(result).toEqual({ ok: true, answer: { q2: ["a"] } });
  });
});
