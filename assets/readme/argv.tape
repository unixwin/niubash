# Git Bash and Niubash calling the same native Windows executable.
# Use a clean x64 Windows cmd.exe session in a fresh working directory.
# Copy this tape there. Install VHS 2.0.1 and FFmpeg. Stage these three files
# (keep both shell distributions intact, renaming their top directories).
#
# Git-Bash\bin\bash.exe
# https://github.com/git-for-windows/git/releases/download/v2.56.1.windows.2/PortableGit-2.56.1.2-64-bit.7z.exe
# archive sha256 61c3b2828a05e801c8b0f70abfd6df3d8af8c25dfd117d96aadb28f6f326f391
# niu\niu.exe
# https://github.com/unixwin/niubash/releases/download/v1.5.8/niubash-v1.5.8-win-x64.tar.gz
# archive sha256 256bd2f3a3f2ce9c6abfd2fa85f099ec02ac3bc17cfa4bc2ad7a0c50cedbac61
# node.exe
# https://nodejs.org/dist/v22.16.0/win-x64/node.exe
# exe sha256 c5ff4c736112dd483c750fd4149d30c8a116db1a49b8b3ec88be4b65e6c86c19
#
# Before recording, check the downloads with certutil -hashfile FILE SHA256.
# Use stock shell defaults. MSYS_NO_PATHCONV, MSYS2_ARG_CONV_EXCL,
# __RUBASH_ARGV_DIALECT, BASH_ENV and NODE_OPTIONS must all be absent.
# Run both Type lines below (contents between backticks) manually in cmd.exe.
# Only record if both exit 0, Git Bash expands the operand to an install path
# and niu delivers one literal /fn main. This probe is specific to that string.
# Run vhs validate argv.tape, then vhs argv.tape. Inspect both results and
# confirm the GIF is at most 15 seconds with
# ffprobe -v error -show_entries format=duration -of csv=p=0 argv.gif

Output argv.gif
Set Shell cmd
Set Columns 82
Set Rows 7
Set FontFamily "Consolas"
Set FontSize 22
Set Padding 24
Set Framerate 24
Set Theme "Catppuccin Mocha"
Set TypingSpeed 27ms

Hide
Type "cls"
Enter
Sleep 500ms
Show
Type `Git-Bash\bin\bash.exe -c "./node.exe -p 'process.argv.slice(1)' '/fn main'"`
Enter
Sleep 2200ms
Type `niu\niu.exe -c "./node.exe -p 'process.argv.slice(1)' '/fn main'"`
Enter
Sleep 3500ms
