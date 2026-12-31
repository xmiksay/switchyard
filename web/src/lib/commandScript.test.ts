import { describe, expect, it } from "vitest";
import {
  hasMultiLineItem,
  isReserved,
  scriptItemProblems,
  scriptLines,
  scriptTextProblems,
  splitItemWarnings,
  variableProblems,
} from "./commandScript";

describe("script problems", () => {
  it("accepts a plain command", () => {
    expect(scriptItemProblems(['dig +short "$name"'])).toEqual([]);
    expect(scriptTextProblems('dig +short "$name"\n')).toEqual([]);
    expect(variableProblems([{ name: "name", type: "string" }], {}, [], ["linux"])).toEqual([]);
  });

  it("numbers a list's problems by row and a text's by editor line, blank lines being no problem", () => {
    expect(scriptItemProblems(["", "ok"])).toContain("line 1 is empty");
    expect(scriptTextProblems(`\n\necho a\n${"x".repeat(4097)}`)).toEqual(["line 4 is longer than 4096 bytes"]);
  });

  it("asks for a line the same way whether the editor is empty, blank or the list has none", () => {
    for (const p of [scriptTextProblems(""), scriptTextProblems(" \n\t\n"), scriptItemProblems([])]) {
      expect(p).toEqual(["the script needs at least one line"]);
    }
  });

  it("warns about a line that reads as continuing onto the next one", () => {
    const w = splitItemWarnings('apt-get install \\\n  curl\ncat <<EOF\nhello\nEOF\ncat <<- \'END\'\nx <<"B"');
    expect(w).toEqual([
      "line 1 ends with \\, but each line runs as a separate item: the next line does not continue it",
      "line 3 starts a heredoc, but each line runs as a separate item: the lines after it are not its body",
      "line 6 starts a heredoc, but each line runs as a separate item: the lines after it are not its body",
      "line 7 starts a heredoc, but each line runs as a separate item: the lines after it are not its body",
    ]);
    expect(splitItemWarnings("echo a\\\\\\")).toHaveLength(1);
  });

  it("does not warn about a here-string, a shift or an escaped character mid-line", () => {
    expect(splitItemWarnings('cat <<< "$x"\necho $((1<<2))\necho a\\ b\necho "<<"')).toEqual([]);
  });

  it("does not warn about a shift without spaces in arithmetic", () => {
    expect(splitItemWarnings("echo $((a<<b))\n((n<<=1))\nx=$(( a<<b )) && cat <<EOF")).toEqual([
      "line 3 starts a heredoc, but each line runs as a separate item: the lines after it are not its body",
    ]);
  });

  it("warns about a trailing \\ followed by whitespace or a CR, not about an escaped backslash", () => {
    expect(splitItemWarnings("cp a\\ \necho a \\  \napt-get install \\\r\necho \\\\\necho \\\\ ")).toEqual([
      "line 1 ends with \\, but each line runs as a separate item: the next line does not continue it",
      "line 2 ends with \\, but each line runs as a separate item: the next line does not continue it",
      "line 3 ends with \\, but each line runs as a separate item: the next line does not continue it",
    ]);
  });

  it("does not warn about a shift in double-quoted arithmetic", () => {
    expect(splitItemWarnings('echo "$((x<<2))"')).toEqual([]);
  });

  it("still warns about a heredoc after a quoted (( or ))", () => {
    for (const line of ['echo "((" && cat <<EOF "))"', "echo '((' <<EOF '))'", 'x="))" ((n++)) && cat <<EOF']) {
      expect(splitItemWarnings(line), line).toEqual([
        "line 1 starts a heredoc, but each line runs as a separate item: the lines after it are not its body",
      ]);
    }
  });

  it("knows a script with an item spanning lines", () => {
    expect(hasMultiLineItem(["echo a", "cat <<EOF\na\nEOF"])).toBe(true);
    expect(hasMultiLineItem(["echo a"])).toBe(false);
  });

  it("flags bad and shadowed params, reserved variables and bad labels", () => {
    const p = variableProblems(
      [{ name: "TOKEN", type: "string" }, { name: "PATH", type: "string" }, { name: "1x", type: "string" }],
      { SY_X: "v", TOKEN: "x" },
      ["TOKEN", "lower"],
      ["Bad Label"],
    );
    expect(p.some((e) => e.includes("TOKEN has the name"))).toBe(true);
    expect(p.some((e) => e.includes("PATH is a reserved"))).toBe(true);
    expect(p.some((e) => e.includes("1x must match"))).toBe(true);
    expect(p.some((e) => e.includes("SY_X is reserved"))).toBe(true);
    expect(p.some((e) => e.includes("vars: TOKEN is also set"))).toBe(true);
    expect(p.some((e) => e.includes("variable lower must match"))).toBe(true);
    expect(p.some((e) => e.includes("runner label"))).toBe(true);
  });

  it("knows the reserved names in any case", () => {
    expect(isReserved("ld_preload")).toBe(true);
    expect(isReserved("home")).toBe(true);
    expect(isReserved("name")).toBe(false);
  });
});

describe("scriptLines", () => {
  it("splits the editor's text into lines, dropping blank ones anywhere", () => {
    expect(scriptLines("\necho a\n\n \t\necho b\n\n  \n")).toEqual(["echo a", "echo b"]);
    expect(scriptLines("  indented\n")).toEqual(["  indented"]);
    expect(scriptLines("")).toEqual([]);
  });
});
