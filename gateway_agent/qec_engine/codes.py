"""CSS codes used by the Q-Bridge QEC engine.

Two code families, built explicitly from their parity-check matrices (no
lookup of published constants):

* ``RepetitionCode(d)`` — d data qubits on a line, d-1 Z-type checks
  Z_i Z_{i+1}. Protects against X (bit-flip) errors only.
* ``RotatedSurfaceCode(d)`` — the rotated planar surface code
  [[d², 1, d]]. Data qubit (r, c), r, c ∈ [0, d). A plaquette is addressed by
  its top-left corner (r, c) ∈ [-1, d-1]²; it covers the in-range qubits of
  {(r,c), (r,c+1), (r+1,c), (r+1,c+1)}. Type: X when (r+c) is even, Z when
  odd. All weight-4 bulk plaquettes are kept; weight-2 boundary plaquettes
  are kept only for X type on the top/bottom edges and only for Z type on the
  left/right edges. That gives (d-1)² + 2(d-1) = d²-1 stabilisers.

  Z checks detect X errors. X errors that end on the top/bottom edges leave
  no Z syndrome there, so the logical X is a column of X and the logical Z is
  a row of Z. The memory-Z observable used throughout is Z_L on row 0.

Every code exposes ``hz`` (Z checks, rows × qubits, detect X errors), ``hx``
(X checks, detect Z errors), ``lz`` / ``lx`` (logical operator supports) and
coordinates for the syndrome grid. ``tests/test_qec_engine_codes.py`` checks
commutation, ranks and distance over GF(2).
"""

from __future__ import annotations

from dataclasses import dataclass, field

import numpy as np

CODE_SURFACE = "surface"
CODE_REPETITION = "repetition"
SUPPORTED_CODES = (CODE_SURFACE, CODE_REPETITION)
SUPPORTED_DISTANCES = {
    CODE_SURFACE: (3, 5, 7),
    CODE_REPETITION: (3, 5, 7, 9, 11),
}


@dataclass
class CSSCode:
    name: str
    distance: int
    num_qubits: int
    hz: np.ndarray  # (num_z_checks, n) uint8 — detects X errors
    hx: np.ndarray  # (num_x_checks, n) uint8 — detects Z errors
    lz: np.ndarray  # (n,) uint8 — support of logical Z
    lx: np.ndarray  # (n,) uint8 — support of logical X
    qubit_coords: list[tuple[int, int]]
    z_check_coords: list[tuple[int, int]]  # plaquette top-left corners
    x_check_coords: list[tuple[int, int]]
    grid_shape: tuple[int, int] = (0, 0)
    meta: dict[str, str] = field(default_factory=dict)

    # -- syndrome grid <-> check vectors ------------------------------------
    def _cell(self, coord: tuple[int, int]) -> tuple[int, int]:
        if self.name == CODE_REPETITION:
            return 0, coord[1]
        return coord[0] + 1, coord[1] + 1

    def syndrome_to_grid(
        self, z_syndrome: np.ndarray, x_syndrome: np.ndarray | None = None
    ) -> list[list[int]]:
        rows, cols = self.grid_shape
        grid = [[0] * cols for _ in range(rows)]
        for i, coord in enumerate(self.z_check_coords):
            if z_syndrome[i]:
                r, c = self._cell(coord)
                grid[r][c] = 1
        if x_syndrome is not None:
            for i, coord in enumerate(self.x_check_coords):
                if x_syndrome[i]:
                    r, c = self._cell(coord)
                    grid[r][c] = 1
        return grid

    def grid_to_syndrome(self, grid: list[list[int]]) -> tuple[np.ndarray, np.ndarray]:
        """Split a syndrome grid into (z_syndrome, x_syndrome).

        Raises ``ValueError`` when the grid has the wrong shape, holds a value
        other than 0/1, or flags a cell where this code has no stabiliser.
        """
        rows, cols = self.grid_shape
        if len(grid) != rows or any(len(row) != cols for row in grid):
            raise ValueError(
                f"syndrome grid for {self.name} d={self.distance} must be {rows}x{cols}"
            )
        valid = set()
        z = np.zeros(len(self.z_check_coords), dtype=np.uint8)
        x = np.zeros(len(self.x_check_coords), dtype=np.uint8)
        for i, coord in enumerate(self.z_check_coords):
            r, c = self._cell(coord)
            valid.add((r, c))
            z[i] = _bit(grid[r][c])
        for i, coord in enumerate(self.x_check_coords):
            r, c = self._cell(coord)
            valid.add((r, c))
            x[i] = _bit(grid[r][c])
        for r in range(rows):
            for c in range(cols):
                v = _bit(grid[r][c])
                if v and (r, c) not in valid:
                    raise ValueError(f"syndrome grid cell ({r},{c}) has no stabiliser")
        return z, x


def _bit(v) -> int:
    if v in (0, 1) and not isinstance(v, bool):
        return int(v)
    raise ValueError("syndrome values must be 0 or 1")


def repetition_code(d: int) -> CSSCode:
    if d < 2:
        raise ValueError("repetition code needs d >= 2")
    hz = np.zeros((d - 1, d), dtype=np.uint8)
    for i in range(d - 1):
        hz[i, i] = 1
        hz[i, i + 1] = 1
    lz = np.zeros(d, dtype=np.uint8)
    lz[0] = 1  # Z_0 is a logical Z
    lx = np.ones(d, dtype=np.uint8)  # X^{⊗d}
    return CSSCode(
        name=CODE_REPETITION,
        distance=d,
        num_qubits=d,
        hz=hz,
        hx=np.zeros((0, d), dtype=np.uint8),
        lz=lz,
        lx=lx,
        qubit_coords=[(0, i) for i in range(d)],
        z_check_coords=[(0, i) for i in range(d - 1)],
        x_check_coords=[],
        grid_shape=(1, d - 1),
        meta={"protects": "X errors only"},
    )


def rotated_surface_code(d: int) -> CSSCode:
    if d < 2:
        raise ValueError("surface code needs d >= 2")
    q_index = {(r, c): r * d + c for r in range(d) for c in range(d)}
    z_rows: list[list[int]] = []
    x_rows: list[list[int]] = []
    z_coords: list[tuple[int, int]] = []
    x_coords: list[tuple[int, int]] = []
    for r in range(-1, d):
        for c in range(-1, d):
            support = [
                q_index[(rr, cc)]
                for rr, cc in ((r, c), (r, c + 1), (r + 1, c), (r + 1, c + 1))
                if (rr, cc) in q_index
            ]
            is_x = (r + c) % 2 == 0
            if len(support) == 4:
                keep = True
            elif len(support) == 2:
                top_bottom = r in (-1, d - 1)
                left_right = c in (-1, d - 1)
                keep = (is_x and top_bottom) or ((not is_x) and left_right)
            else:
                keep = False  # corners (weight 1)
            if not keep:
                continue
            if is_x:
                x_rows.append(support)
                x_coords.append((r, c))
            else:
                z_rows.append(support)
                z_coords.append((r, c))
    n = d * d
    hz = np.zeros((len(z_rows), n), dtype=np.uint8)
    for i, sup in enumerate(z_rows):
        hz[i, sup] = 1
    hx = np.zeros((len(x_rows), n), dtype=np.uint8)
    for i, sup in enumerate(x_rows):
        hx[i, sup] = 1
    lz = np.zeros(n, dtype=np.uint8)
    lz[[q_index[(0, c)] for c in range(d)]] = 1  # Z on row 0
    lx = np.zeros(n, dtype=np.uint8)
    lx[[q_index[(r, 0)] for r in range(d)]] = 1  # X on column 0
    return CSSCode(
        name=CODE_SURFACE,
        distance=d,
        num_qubits=n,
        hz=hz,
        hx=hx,
        lz=lz,
        lx=lx,
        qubit_coords=[(r, c) for r in range(d) for c in range(d)],
        z_check_coords=z_coords,
        x_check_coords=x_coords,
        grid_shape=(d + 1, d + 1),
        meta={"layout": "rotated, plaquette grid indexed by top-left corner + 1"},
    )


def build_code(code_type: str, d: int) -> CSSCode:
    if code_type == CODE_SURFACE:
        return rotated_surface_code(d)
    if code_type == CODE_REPETITION:
        return repetition_code(d)
    raise ValueError(
        f"unsupported code_type {code_type!r}; supported: {SUPPORTED_CODES}"
    )


def code_for_grid(code_type: str, grid: list[list[int]]) -> CSSCode:
    """Infer the distance from a syndrome grid's shape."""
    rows = len(grid)
    cols = len(grid[0]) if rows else 0
    if code_type == CODE_SURFACE:
        if rows != cols or rows < 4:
            raise ValueError(
                "surface-code syndrome grid must be (d+1)x(d+1) with d >= 3"
            )
        d = rows - 1
    elif code_type == CODE_REPETITION:
        if rows != 1 or cols < 2:
            raise ValueError(
                "repetition-code syndrome grid must be 1x(d-1) with d >= 3"
            )
        d = cols + 1
    else:
        raise ValueError(f"unsupported code_type {code_type!r}")
    if d not in SUPPORTED_DISTANCES[code_type]:
        raise ValueError(
            f"d={d} not supported for {code_type}; "
            f"supported: {SUPPORTED_DISTANCES[code_type]}"
        )
    return build_code(code_type, d)
