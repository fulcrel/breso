import type { IBufferCell, Terminal } from "@xterm/xterm";

function cellStyleKey(cell: IBufferCell): string {
  const fgMode = cell.isFgDefault()
    ? 0
    : cell.isFgRGB()
      ? 2
      : 1;
  const bgMode = cell.isBgDefault()
    ? 0
    : cell.isBgRGB()
      ? 2
      : 1;
  return `${fgMode}:${cell.getFgColor()}|${bgMode}:${cell.getBgColor()}|${cell.isBold() ? 1 : 0}${cell.isDim() ? 1 : 0}${cell.isItalic() ? 1 : 0}${cell.isUnderline() ? 1 : 0}${cell.isInverse() ? 1 : 0}${cell.isInvisible() ? 1 : 0}${cell.isStrikethrough() ? 1 : 0}`;
}

function cellToSgr(cell: IBufferCell): string {
  const codes: number[] = [0];
  if (cell.isBold()) codes.push(1);
  if (cell.isDim()) codes.push(2);
  if (cell.isItalic()) codes.push(3);
  if (cell.isUnderline()) codes.push(4);
  if (cell.isInverse()) codes.push(7);
  if (cell.isInvisible()) codes.push(8);
  if (cell.isStrikethrough()) codes.push(9);

  if (cell.isFgRGB()) {
    const c = cell.getFgColor();
    codes.push(38, 2, (c >> 16) & 255, (c >> 8) & 255, c & 255);
  } else if (cell.isFgPalette()) {
    const idx = cell.getFgColor();
    if (idx < 8) {
      codes.push(30 + idx);
    } else if (idx < 16) {
      codes.push(90 + (idx - 8));
    } else {
      codes.push(38, 5, idx);
    }
  }

  if (cell.isBgRGB()) {
    const c = cell.getBgColor();
    codes.push(48, 2, (c >> 16) & 255, (c >> 8) & 255, c & 255);
  } else if (cell.isBgPalette()) {
    const idx = cell.getBgColor();
    if (idx < 8) {
      codes.push(40 + idx);
    } else if (idx < 16) {
      codes.push(100 + (idx - 8));
    } else {
      codes.push(48, 5, idx);
    }
  }

  return `\x1b[${codes.join(";")}m`;
}

/**
 * Serializes the currently visible terminal buffer (normal or alternate screen) plus recent
 * scrollback into self-contained ANSI text. Guaranteed valid UTF-8 with no truncated escape
 * sequences or alternate-screen wipe codes.
 */
export function serializeTerminalSnapshot(
  term: Terminal,
  maxLines = 180
): string {
  const buf = term.buffer.active;
  const totalLines = buf.length;
  if (totalLines === 0) return "";

  const startY = Math.max(0, totalLines - maxLines);
  const rawLines: Array<{ text: string; isWrapped: boolean }> = [];
  const reusableCell = buf.getNullCell();
  const defaultKey = "0:0|0:0|0000000";

  for (let y = startY; y < totalLines; y++) {
    const line = buf.getLine(y);
    if (!line) {
      rawLines.push({ text: "", isWrapped: false });
      continue;
    }

    const nextIsWrapped = Boolean(
      y + 1 < totalLines && buf.getLine(y + 1)?.isWrapped
    );

    // Find rightmost non-empty cell so we don't bloat snapshots with trailing spaces,
    // EXCEPT when the next physical row is a soft-wrap continuation (preserve trailing space before wrap).
    let lastNonEmpty = -1;
    if (nextIsWrapped) {
      lastNonEmpty = line.length - 1;
    } else {
      for (let x = line.length - 1; x >= 0; x--) {
        const cell = line.getCell(x, reusableCell);
        if (!cell) continue;
        const ch = cell.getChars();
        if ((ch && ch !== " ") || !cell.isBgDefault()) {
          lastNonEmpty = x;
          break;
        }
      }
    }

    if (lastNonEmpty < 0) {
      rawLines.push({ text: "", isWrapped: Boolean(line.isWrapped) });
      continue;
    }

    let out = "";
    let prevKey = defaultKey;
    let styled = false;

    for (let x = 0; x <= lastNonEmpty; x++) {
      const cell = line.getCell(x, reusableCell);
      if (!cell) continue;
      const width = cell.getWidth();
      if (width === 0) continue; // second cell of wide CJK / emoji glyph

      const key = cellStyleKey(cell);
      if (key !== prevKey) {
        if (key === defaultKey) {
          out += "\x1b[0m";
          styled = false;
        } else {
          out += cellToSgr(cell);
          styled = true;
        }
        prevKey = key;
      }
      const ch = cell.getChars();
      out += ch || " ";
    }

    if (styled) {
      out += "\x1b[0m";
    }
    rawLines.push({ text: out, isWrapped: Boolean(line.isWrapped) });
  }

  // Merge soft-wrapped physical lines back into logical lines so replaying into
  // a different terminal width preserves natural reflow and copy/paste
  const logicalLines: string[] = [];
  for (const row of rawLines) {
    if (row.isWrapped && logicalLines.length > 0) {
      logicalLines[logicalLines.length - 1] += row.text;
    } else {
      logicalLines.push(row.text);
    }
  }

  // Trim leading/trailing blank lines and filter only Breso-owned transient banners or duplicate dividers
  const stripAnsi = (s: string) => s.replace(/\x1b\[[0-9;?]*[A-Za-z]/g, "").trim();
  const filtered: string[] = [];
  for (const line of logicalLines) {
    const plain = stripAnsi(line);
    if (plain === "%" || plain.startsWith("\u200B")) {
      continue;
    }
    if (plain === "─── Session restored ───") {
      // Avoid stacking consecutive restore dividers across repeated restarts
      const prevNonEmpty = [...filtered]
        .reverse()
        .find((l) => stripAnsi(l) !== "");
      if (!prevNonEmpty || stripAnsi(prevNonEmpty) === "─── Session restored ───") {
        continue;
      }
    }
    filtered.push(line);
  }

  let first = 0;
  while (first < filtered.length && filtered[first] === "") first++;
  let last = filtered.length - 1;
  while (last >= first && filtered[last] === "") last--;

  if (first > last) return "";
  return filtered.slice(first, last + 1).join("\r\n") + "\r\n";
}
