import { IpcError } from "./error";

/** ASCII letters in lower case, other characters as they are. */
export function lowerAscii(text: string): string {
  return text.replace(/[A-Z]/g, (letter) => letter.toLowerCase());
}

export interface TextFilter {
  keeps(texts: readonly string[]): boolean;
  /** It keeps what lacks its text, so that a text that matches is what it drops. */
  readonly negated: boolean;
}

const ASCII_CLASS =
  /^\[:\^?(?:alnum|alpha|ascii|blank|cntrl|digit|graph|lower|print|punct|space|upper|word|xdigit):\]/;

/**
 * Refuses what JavaScript's `RegExp` reads and Rust's `regex` crate does not
 * (regex-syntax 0.8): a look-around, a back-reference, `\1` or `\k<name>`,
 * and `\0`, which it reads as one. Returns the pattern with each class
 * written as the crate reads it, where it reads it otherwise than `RegExp`
 * does: hyphens and a `]` first in a class are members, and a class in a class
 * adds its members to the outer one.
 */
function readPattern(pattern: string): string {
  let read = "";
  let at = 0;
  while (at < pattern.length) {
    if (pattern.charAt(at) === "[") {
      const set = readClass(pattern, at);
      read += `[${set.negated ? "^" : ""}${set.members}]`;
      at = set.end;
    } else if (
      pattern.charAt(at) === "(" &&
      /^\?<?[=!]/.test(pattern.slice(at + 1))
    ) {
      throw new SyntaxError("look-around is not supported");
    } else {
      const item = primitive(pattern, at);
      read += item;
      at += item.length;
    }
  }
  return read;
}

function primitive(pattern: string, at: number): string {
  if (pattern.charAt(at) !== "\\") return pattern.charAt(at);
  if (/[0-9k]/.test(pattern.charAt(at + 1))) {
    throw new SyntaxError("back-references are not supported");
  }
  return pattern.slice(at, at + 2);
}

interface Class {
  readonly negated: boolean;
  readonly members: string;
  readonly end: number;
}

/**
 * The class that opens at `open`. A class inside it, other than an ASCII
 * class or a negated one, which are left as they were written, is flattened;
 * a `[` after the hyphen of a range ends the range.
 */
function readClass(pattern: string, open: number): Class {
  let at = open + 1;
  const negated = pattern.charAt(at) === "^";
  if (negated) at++;
  let members = "";
  while (pattern.charAt(at) === "-") {
    members += "\\-";
    at++;
  }
  if (members === "" && pattern.charAt(at) === "]") {
    members = "\\]";
    at++;
  }
  while (at < pattern.length) {
    if (pattern.charAt(at) === "]") return { negated, members, end: at + 1 };
    if (pattern.charAt(at) === "[") {
      const ascii = ASCII_CLASS.exec(pattern.slice(at))?.[0];
      if (ascii !== undefined) {
        members += ascii;
        at += ascii.length;
      } else {
        const inner = readClass(pattern, at);
        members += inner.negated ? pattern.slice(at, inner.end) : inner.members;
        at = inner.end;
      }
      continue;
    }
    let item = primitive(pattern, at);
    at += item.length;
    if (pattern.charAt(at) === "-" && !/[\]-]/.test(pattern.charAt(at + 1))) {
      const end = primitive(pattern, at + 1);
      item += `-${end}`;
      at += 1 + end.length;
    }
    members += item === "-" ? "\\-" : item;
  }
  throw new SyntaxError("the character class is not closed");
}

/**
 * A substring in any case of ASCII letters; `!` before it negates; `/…/`
 * is a regex in any case, `!/…/` its negation. Until the closing slash the
 * text is a substring. Null for text that keeps every row.
 */
export function parseText(source: string): TextFilter | null {
  const text = source.replace(/^[\t\n\f\r ]+|[\t\n\f\r ]+$/g, "");
  const negated = text.startsWith("!");
  const rest = negated ? text.slice(1) : text;
  let hit: (text: string) => boolean;
  if (rest.length >= 2 && rest.startsWith("/") && rest.endsWith("/")) {
    const pattern = rest.slice(1, -1);
    let regex: RegExp;
    try {
      regex = new RegExp(readPattern(pattern), "i");
    } catch (error) {
      throw new IpcError(
        "filter.invalid-regex",
        `the filter /${pattern}/ is no regex: ${String(error)}`,
      );
    }
    hit = (text) => regex.test(text);
  } else if (rest === "") {
    return null;
  } else {
    const needle = lowerAscii(rest);
    hit = (text) => lowerAscii(text).includes(needle);
  }
  return { keeps: (texts) => texts.some(hit) !== negated, negated };
}
