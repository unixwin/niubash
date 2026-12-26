"""CPython 3.11+ x64 Windows only. Run once in a clean test VM."""
import ctypes as C
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

JS = ("import assert from 'node:assert/strict'; const x={a:1,b:{c:2,d:'例'}};"
      " assert.equal(x.b?.c,2); console.log(x.b.d);"
      " await new Promise(done=>setTimeout(done,350))")
COMMAND = 'node --input-type=module -e "' + JS + '"'
CAP = 512 * 1024**2
MAX_PIDS = 4
D, S, H = C.c_uint32, C.c_uint64, C.c_void_p

class Limits(C.Structure):
    _fields_ = [('times', S*2), ('flags', D), ('ws', S*2), ('active', D),
                ('affinity', S), ('priority', D), ('scheduling', D),
                ('io', S*6), ('process', S), ('job', S),
                ('peak_process', S), ('peak_job', S)]

class Pids(C.Structure):
    _fields_ = [('assigned', D), ('count', D), ('ids', S*MAX_PIDS)]

class Memory(C.Structure):
    _fields_ = [('cb', D), ('faults', D), ('counters', S*8), ('private', S)]

def limits():
    if (C.sizeof(Limits), Limits.job.offset, Memory.private.offset, C.sizeof(Pids)) != (144,120,72,40):
        raise RuntimeError('unexpected ABI')
    x = Limits()
    x.flags = 0x2000 | 0x200 | 0x8  # kill on close, job memory, active process
    x.job, x.active = CAP, MAX_PIDS
    return x

def emit(**row):
    print(json.dumps(row), flush=True)

def run(niu, node):
    import _winapi as win
    import msvcrt
    k = C.WinDLL('kernel32', use_last_error=True)
    def fn(name, result, *args):
        f = getattr(k, name)
        f.restype, f.argtypes = result, args
        return f
    def check(result):
        if not result:
            raise C.WinError(C.get_last_error())
        return result
    create = fn('CreateJobObjectW', H, H, C.c_wchar_p)
    configure = fn('SetInformationJobObject', D, H,D,H,D)
    query = fn('QueryInformationJobObject', D, H,D,H,D,H)
    assign = fn('AssignProcessToJobObject', D, H,H)
    resume = fn('ResumeThread', D, H)
    op = fn('OpenProcess', H, D,D,D)
    member = fn('IsProcessInJob', D, H,H,H)
    memory = fn('K32GetProcessMemoryInfo', D, H,H,D)
    image = fn('QueryFullProcessImageNameW', D, H,D,H,H)
    def read(job, cls, obj):
        check(query(job, cls, C.byref(obj), C.sizeof(obj), None))
        return obj
    def sha(p):
        with p.open('rb') as f:
            return hashlib.file_digest(f, 'sha256').hexdigest()
    emit(niu_sha256=sha(niu), node_sha256=sha(node), cap_bytes=CAP,
         deadline_ms=5000, stdin='NUL', command=COMMAND)
    with tempfile.TemporaryDirectory() as folder, open(os.devnull,'rb') as inp, \
            tempfile.TemporaryFile() as out, ExitStack() as cleanup:
        root = os.environ['SystemRoot']
        env = dict(SystemRoot=root, WINDIR=root, TEMP=folder, TMP=folder,
                   HOME=folder, USERPROFILE=folder, APPDATA=folder, LOCALAPPDATA=folder,
                   ComSpec=root+r'\System32\cmd.exe', PATHEXT='.EXE;.CMD;.BAT;.COM',
                   PATH=os.pathsep.join([str(node.parent),root+r'\System32',root]))
        si = subprocess.STARTUPINFO()
        si.dwFlags = subprocess.STARTF_USESTDHANDLES
        si.hStdInput, si.hStdOutput = handles = [msvcrt.get_osfhandle(f.fileno()) for f in (inp,out)]
        si.hStdError = si.hStdOutput
        si.lpAttributeList = {'handle_list': handles}
        job = check(create(None,None))
        cleanup.callback(win.CloseHandle,job)
        hp = ht = None
        seen = set()
        try:
            x = limits()
            check(configure(job,9,C.byref(x),C.sizeof(x)))
            actual = read(job,9,Limits())
            if actual.flags & x.flags != x.flags or actual.job != CAP or actual.active != MAX_PIDS:
                raise RuntimeError('job limits not confirmed')
            for h in handles:
                os.set_handle_inheritable(h,True)
            try:
                hp,ht,pid,_ = win.CreateProcess(str(niu),subprocess.list2cmdline([str(niu),'-c',COMMAND]),
                    None,None,True,0x4 | subprocess.CREATE_NO_WINDOW,env,folder,si)
            finally:
                for h in handles:
                    os.set_handle_inheritable(h,False)
            check(assign(job,hp))
            t0 = time.monotonic()
            if resume(ht) != 1:
                raise RuntimeError('failed to resume suspended niu')
            while True:
                elapsed = int((time.monotonic()-t0)*1000)
                if elapsed >= 5000:
                    raise TimeoutError('5 s')
                ids = read(job,3,Pids())
                for p in ids.ids[:ids.count]:
                    h = op(0x410,False,p)
                    if not h:
                        continue  # process may already have exited
                    try:
                        inside = D()
                        check(member(h,job,C.byref(inside)))
                        if not inside.value:
                            continue
                        name, n = C.create_unicode_buffer(32768), D(32768)
                        m = Memory(cb=C.sizeof(Memory))
                        if image(h,0,name,C.byref(n)) and memory(h,C.byref(m),m.cb):
                            path = Path(name.value)
                            role = 'niu' if p == pid else 'node' if path == node else 'other'
                            seen.add(role)
                            emit(ms=elapsed,pid=p,role=role,exe=path.name,private_bytes=m.private)
                    finally:
                        win.CloseHandle(h)
                if not ids.assigned and win.WaitForSingleObject(hp,0) == 0:
                    break
                time.sleep(0.05)
            code = win.GetExitCodeProcess(hp)
            out.seek(0)
            output = out.read(1024).decode('utf8','replace').strip()
            emit(exit_code=code,job_peak_bytes=read(job,9,Limits()).peak_job,
                 marker=output=='例',observed=sorted(seen))
            return 0 if code == 0 and output == '例' and {'niu','node'} <= seen else 1
        finally:
            if hp is not None:
                try:
                    if win.WaitForSingleObject(hp,0) != 0:
                        win.TerminateProcess(hp,2)
                finally:
                    win.CloseHandle(ht)
                    win.CloseHandle(hp)

def main():
    if sys.platform != 'win32' or sys.implementation.name != 'cpython' or C.sizeof(H)!=8 or sys.version_info < (3,11):
        sys.exit('Requires Windows x64 CPython 3.11+')
    if len(sys.argv)!=3:
        sys.exit('python sample.py bin/niu.exe bin/node.exe')
    niu,node = [Path(s).resolve(strict=True) for s in sys.argv[1:]]
    if niu.name.lower()!='niu.exe' or node.name.lower()!='node.exe':
        sys.exit('expected niu.exe and node.exe')
    try:
        return run(niu,node)
    except Exception as err:
        emit(error=type(err).__name__,winerror=getattr(err,'winerror',None))
        return 2

if __name__=='__main__':
    sys.exit(main())
