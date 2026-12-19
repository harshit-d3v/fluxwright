"""Linux container supervisor. Reap orphan grandchildren when PID 1 is not an init."""
import ctypes, os, sys, time
if ctypes.CDLL(None).prctl(36, 1, 0, 0, 0):
    sys.exit("PR_SET_CHILD_SUBREAPER failed")
pid = os.fork()
if not pid:
    os.execvp(sys.argv[1], sys.argv[1:])
while True:
    child, status = os.wait()
    if child == pid:
        break
deadline = time.monotonic() + 10
while True:
    try:
        if not os.waitpid(-1,os.WNOHANG)[0]:
            if time.monotonic() > deadline:
                sys.exit("descendants still running after 10s")
            time.sleep(.05)
    except ChildProcessError:
        break
sys.exit(os.waitstatus_to_exitcode(status))
