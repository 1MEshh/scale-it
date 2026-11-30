import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const EXCLUDED_DIRS = new Set(["node_modules", "dist", "target", ".git"]);
const TEXT_EXTENSIONS = new Set([
  ".ts",
  ".tsx",
  ".js",
  ".jsx",
  ".mjs",
  ".cjs",
  ".json",
  ".html",
  ".css",
  ".rs",
  ".toml",
  ".yml",
  ".yaml",
  ".sh",
  ".md",
  ".txt",
  ".glsl",
]);

function collectFiles(dir: string, relBase = ""): string[] {
  const entries = fs.readdirSync(dir, { withFileTypes: true });
  const files: string[] = [];

  for (const entry of entries) {
    const relPath = relBase ? `${relBase}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      if (EXCLUDED_DIRS.has(entry.name) || relPath === "src-tauri/target") {
        continue;
      }
      files.push(...collectFiles(path.join(dir, entry.name), relPath));
    } else if (entry.isFile()) {
      const ext = path.extname(entry.name).toLowerCase();
      if (TEXT_EXTENSIONS.has(ext)) {
        files.push(relPath);
      }
    }
  }
  return files;
}

const LOCAL_PATH_PATTERN = new RegExp(
  [
    ["/", "home", "/[a-zA-Z0-9._-]+"].join(""),
    ["/", "Users", "/"].join(""),
    ["C:", "\\\\", "Users", "\\\\"].join(""),
  ].join("|"),
);

const SECRET_PATTERN = new RegExp(
  "(?:^|[^a-zA-Z0-9_])(" +
    [
      ["gh", "p_[a-zA-Z0-9]{10,}"].join(""),
      ["github_", "pat_[a-zA-Z0-9_]{10,}"].join(""),
      ["AK", "IA[0-9A-Z]{16}"].join(""),
      ["s", "k-[a-zA-Z0-9_-]{16,}"].join(""),
    ].join("|") +
    ")",
);

const DANGEROUS_JS_PATTERN = new RegExp(
  [
    ["dangerously", "SetInnerHTML"].join(""),
    ["(?:^|[^a-zA-Z0-9_.])ev", "al\\("].join(""),
  ].join("|"),
);

describe("Repository security leak scanner", () => {
  const files = collectFiles(REPO_ROOT);

  it("discovers tracked/source files to scan", () => {
    expect(files.length).toBeGreaterThan(0);
  });

  it("contains zero local machine paths or usernames", () => {
    const violations: string[] = [];
    for (const relPath of files) {
      const content = fs.readFileSync(path.join(REPO_ROOT, relPath), "utf8");
      if (LOCAL_PATH_PATTERN.test(content)) {
        violations.push(relPath);
      }
    }
    expect(violations).toEqual([]);
  });

  it("contains zero API keys or token prefixes", () => {
    const violations: string[] = [];
    for (const relPath of files) {
      const content = fs.readFileSync(path.join(REPO_ROOT, relPath), "utf8");
      if (SECRET_PATTERN.test(content)) {
        violations.push(relPath);
      }
    }
    expect(violations).toEqual([]);
  });

  it("contains zero dangerous JS execution/DOM sinks", () => {
    const violations: string[] = [];
    for (const relPath of files) {
      const content = fs.readFileSync(path.join(REPO_ROOT, relPath), "utf8");
      if (DANGEROUS_JS_PATTERN.test(content)) {
        violations.push(relPath);
      }
    }
    expect(violations).toEqual([]);
  });
});
