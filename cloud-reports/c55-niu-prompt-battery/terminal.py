"""The small xterm subset used by these probes. Coordinates sent on the wire are 1-based."""
import codecs
import re
import unicodedata


class Screen:
    def __init__(self, cols, rows):
        self.cols, self.rows = cols, rows
        self.grid = [self.blank() for _ in range(rows)]
        self.y = self.x = 0
        self.pending = False
        self.saved = None
        self.decoder = codecs.getincrementaldecoder("utf-8")()
        self.tail = ""

    def blank(self):
        return [" "] * self.cols

    def snapshot(self):
        lines = ["".join(row).rstrip(" ") for row in self.grid]
        while lines and lines[-1] == "":
            lines.pop()
        return dict(lines=lines, row=self.y + 1, column=self.x + 1,
                    wrap_pending=self.pending)

    def move(self, y, x):
        self.y = min(self.rows - 1, max(0, y))
        self.x = min(self.cols - 1, max(0, x))
        self.pending = False

    def down(self):
        if self.y == self.rows - 1:
            self.grid.pop(0)
            self.grid.append(self.blank())
        else:
            self.y += 1
        self.pending = False

    def put(self, ch):
        if unicodedata.combining(ch):
            col = self.x if self.pending else max(0, self.x - 1)
            self.grid[self.y][col] += ch
            return
        w = 2 if unicodedata.east_asian_width(ch) in "WF" else 1
        if self.pending or self.x + w > self.cols:
            self.down()
            self.x = 0
        self.grid[self.y][self.x:self.x+w] = [ch] + [""] * (w - 1)
        self.x += w
        if self.x == self.cols:
            self.pending = True
            self.x -= 1

    def csi(self, param, op):
        if op == "m" or (op in "hl" and param in ("?25", "?2004", "?2026")):
            return
        if param == "6" and op == "n":
            return f"\x1b[{self.y+1};{self.x+1}R".encode()
        a = [int(v or "0") for v in param.split(";")]
        n = a[0] or 1
        y, x = self.y, self.x
        row = self.grid[y]
        if op in "Hf":
            self.move(n - 1, ((a[1] if len(a) > 1 else 1) or 1) - 1)
        elif op in "ABCD":
            self.move(y + n * ((op == "B") - (op == "A")),
                      x + n * ((op == "C") - (op == "D")))
        elif op == "G":
            self.move(y, n - 1)
        elif op in "JK" and param in ("0", "", "2"):
            start = 0 if param == "2" else x
            row[start:] = self.blank()[start:]
            if op == "J":
                for i in range(0 if param == "2" else y + 1, self.rows):
                    self.grid[i] = self.blank()
            self.pending = False
        elif op == "P":
            row[x:] = (row[x+n:] + self.blank())[:self.cols-x]
        elif op == "@":
            row[x:] = ([" "] * n + row[x:])[:self.cols-x]
        else:
            raise ValueError(f"unknown CSI {param!r} {op}")

    def feed(self, data):
        self.tail += self.decoder.decode(data)
        replies = []
        while self.tail:
            ch = self.tail[0]
            if ch == "\x1b":
                if len(self.tail) == 1:
                    break
                kind = self.tail[1]
                if kind == "[":
                    m = re.match(r"\x1b\[([0-?]*)([@-~])", self.tail)
                    if not m:
                        break
                    self.tail = self.tail[m.end():]
                    reply = self.csi(*m.groups())
                    if reply:
                        replies.append(reply)
                    continue
                if kind == "]":
                    m = re.match(r"\x1b\].*?(?:\a|\x1b\\)", self.tail, re.S)
                    if not m:
                        break
                    self.tail = self.tail[m.end():]
                    continue
                if kind == "7":
                    self.saved = (self.y, self.x, self.pending)
                elif kind == "8":
                    self.y, self.x, self.pending = self.saved
                else:
                    raise ValueError(repr(self.tail[:32]))
                self.tail = self.tail[2:]
                continue
            self.tail = self.tail[1:]
            if ch == "\r":
                self.move(self.y, 0)
            elif ch == "\n":
                self.down()
            elif ch == "\b":
                self.move(self.y, self.x - 1)
            elif ch == "\t":
                self.move(self.y, 8 * (1 + self.x // 8))
            elif ch in "\a\0\1\2":
                pass
            elif ord(ch) < 32:
                raise ValueError(repr(ch))
            else:
                self.put(ch)
        return replies
