"""Import + behaviour smoke test for the PyO3 module (run inside the arm64 image)."""
import platform
import struct

import sq_qplane as s

print("sq_qplane", s.version(), "on", platform.machine(), platform.python_version())
amps = s.statevector("H 0\nCX 0 1")
re0, im0, re1, im1, re2, im2, re3, im3 = struct.unpack("<8d", amps)
assert abs(re0 - 2 ** -0.5) < 1e-15 and abs(re3 - 2 ** -0.5) < 1e-15 and re1 == re2 == 0
q = s.parse_qasm3('OPENQASM 3.0;\ninclude "stdgates.inc";\nqubit[2] q;\nh q[0];\ncx q[0], q[1];\n')
assert q == "H 0\nCX 0 1\n", q
try:
    s.parse_qasm3("qubit[2] q;\ncx q[0], q[9];")
    raise SystemExit("diagnostic expected")
except ValueError as e:
    assert str(e).startswith("2:10:"), e
c = s.generate_surface_code(3, 3, "z", "circuit", 0.001)
total, fails = s.single_fault_check(c)
assert total > 0 and fails == 0, (total, fails)
r = s.memory_experiment(s.generate_surface_code(5, 5, "z", "circuit", 0.005), 20000, 1)
print("d=5 p=0.005 UF logical error rate", r["logical_error_rate"], "single faults", total, "failures", fails)
# W2 additions: counts, noise insertion, explicit-graph UF
assert s.sample_counts("X 0\nM 0 1 2", 10, 5, "frame") == {"001": 10}
assert set(s.sample_counts("H 0\nCX 0 1\nM 0 1", 500, 9)) == {"00", "11"}
assert "X_ERROR(0.02) 0 1" in s.apply_noise("CX 0 1\nM 0 1", 0.01, 0.02)
edges = [(0, 1, 0.01, 0), (1, -1, 0.01, 1), (0, -1, 0.01, 0)]
assert s.uf_correction_graph(2, edges, [1]) == (1, [(1, -1, 1)])
assert s.uf_decode_graph(2, edges, bytes([2, 3, 0]), 3) == [1, 0, 0]
rec, rnd = s.tableau_shot("H 0\nCX 0 1\nM 0 1", 2, 3)
assert rec[0] == rec[1] and rnd == [True, False], (rec, rnd)
assert s.tableau_shot("X 1\nM 1", 2, 0) == ([True], [False])
print("SMOKE OK")
