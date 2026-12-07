"""Peak RSS of the PyO3 path for one state-vector size (run in a fresh process per n)."""
import resource
import sys
import time

import sq_qplane

n = int(sys.argv[1])
base = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss * 1024
t = time.time()
text = "\n".join(f"H {q}" for q in range(n)) + "\n" + "\n".join(f"CX {q} {q + 1}" for q in range(n - 1))
amps = sq_qplane.statevector(text, n)  # engine state + returned bytes copy
assert len(amps) == 16 << n
peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss * 1024  # ru_maxrss is KiB on Linux
print(f'{{"path":"pyo3-statevector","n":{n},"peak_rss_bytes":{peak},"baseline_rss_bytes":{base},"seconds":{time.time() - t:.3f}}}')
