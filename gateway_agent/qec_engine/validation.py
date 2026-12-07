"""Validation helpers shared by the tests and ``scripts/qec_validate.py``."""

from __future__ import annotations

import itertools
import math

import numpy as np

from .codes import CSSCode
from .decoders import Decoder
from .graph import DecodingGraph


def qubit_error_failures(
    code: CSSCode, decoder: Decoder, weight: int
) -> tuple[int, int]:
    """Exhaustive: every X error of the given weight on data qubits.

    The decoder (built on the code-capacity graph of ``code.hz``) must predict
    the logical-Z flip of the error. Returns (failures, total patterns).
    """
    fails = 0
    total = 0
    for qs in itertools.combinations(range(code.num_qubits), weight):
        e = np.zeros(code.num_qubits, dtype=np.uint8)
        e[list(qs)] = 1
        syn = (code.hz @ e) % 2
        obs = int(e @ code.lz) % 2
        total += 1
        if int(decoder.decode(syn)[0]) != obs:
            fails += 1
    return fails, total


def single_fault_failures(graph: DecodingGraph, decoder: Decoder) -> list[int]:
    """Edges (single fault mechanisms) whose syndrome decodes to the wrong
    logical class. Empty list = all single faults corrected."""
    bad = []
    for i in range(len(graph.edges)):
        syn = graph.syndrome_of([i])
        if not np.array_equal(decoder.decode(syn), graph.observables_of([i])):
            bad.append(i)
    return bad


def two_proportion_z(k1: int, n1: int, k2: int, n2: int) -> float:
    p = (k1 + k2) / (n1 + n2)
    if p <= 0 or p >= 1:
        return 0.0
    se = math.sqrt(p * (1 - p) * (1 / n1 + 1 / n2))
    return (k1 / n1 - k2 / n2) / se


def paired_counts(fail_a: np.ndarray, fail_b: np.ndarray) -> dict[str, int]:
    """Discordant pairs for a McNemar comparison on the same samples."""
    return {
        "a_only": int(np.sum(fail_a & ~fail_b)),
        "b_only": int(np.sum(fail_b & ~fail_a)),
        "both": int(np.sum(fail_a & fail_b)),
    }
