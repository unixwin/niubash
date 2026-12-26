import os
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch, Mock
import sample as s

class Fixture(unittest.TestCase):
    def test_layout(self):
        x=s.limits()
        self.assertEqual((x.flags,x.job,x.active),(0x2208,536870912,4))

    def test_guards(self):
        for mode in ['bad_cap','assign_failure','timeout']:
            with self.subTest(mode=mode):
                win=Mock()
                win.CreateProcess.return_value=(100,101,102,0)
                win.WaitForSingleObject.return_value=258
                k=Mock()
                k.CreateJobObjectW.return_value=42
                def read(job,cls,buf,n,ret):
                    x=s.limits()
                    if mode=='bad_cap':
                        x.job=0
                    s.C.memmove(buf,s.C.byref(x),n)
                    return 1
                k.QueryInformationJobObject.side_effect=read
                if mode=='assign_failure':
                    k.AssignProcessToJobObject.side_effect=OSError()
                k.ResumeThread.return_value=1
                with patch.dict(sys.modules,{'_winapi':win,'msvcrt':SimpleNamespace(get_osfhandle=int)}), \
                     patch.dict(os.environ,SystemRoot='mock-system'), \
                     patch.object(s.C,'WinDLL',create=True,return_value=k), \
                     patch.object(os,'set_handle_inheritable',create=True), \
                     patch.multiple(s.subprocess,STARTUPINFO=SimpleNamespace,STARTF_USESTDHANDLES=256,CREATE_NO_WINDOW=0x8000000,create=True), \
                     patch.object(s,'emit'),patch.object(s.time,'monotonic',side_effect=[0,5]):
                    p=Path(__file__)
                    with self.assertRaises({'bad_cap':RuntimeError,'assign_failure':OSError,'timeout':TimeoutError}[mode]):
                        s.run(p,p)
                win.CloseHandle.assert_any_call(42)
                if mode=='bad_cap':
                    win.CreateProcess.assert_not_called()
                else:
                    self.assertTrue(win.CreateProcess.call_args.args[5] & 4)
                    win.TerminateProcess.assert_called_once_with(100,2)
                self.assertEqual(k.ResumeThread.call_count,int(mode=='timeout'))

if __name__=='__main__':
    unittest.main()
