"""Independent reference: Stim-generated circuits decoded by PyMatching's own
``Matching.from_detector_error_model``.

Used by the validation tests and ``scripts/qec_validate.py``; never by the
endpoints. The reference shares no code with ``codes.py`` / ``graph.py`` /
the samplers in ``experiments.py``:

* code-capacity  ↔ ``rounds=1``, ``before_round_data_depolarization = 1.5·p``
  (a depolarising channel of strength 1.5p flips Z-measurements with
  probability 2/3·1.5p = p, i.e. the same bit-flip rate as our model), no
  other noise.
* phenomenological ↔ the same data noise each round plus
  ``before_measure_flip_probability = p`` (ancilla and final data read-out).
* circuit-level ↔ identical Stim circuit, but PyMatching builds the graph.
"""

from __future__ import annotations

import numpy as np

from .experiments import (
    MODEL_CIRCUIT_LEVEL,
    MODEL_CODE_CAPACITY,
    MODEL_PHENOMENOLOGICAL,
    stim_memory_circuit,
)


def reference_circuit(code_type: str, d: int, model: str, p: float, rounds: int):
    if model == MODEL_CODE_CAPACITY:
        return stim_memory_circuit(code_type, d, 1, data_p=1.5 * p)
    if model == MODEL_PHENOMENOLOGICAL:
        return stim_memory_circuit(code_type, d, rounds, data_p=1.5 * p, measure_p=p)
    if model == MODEL_CIRCUIT_LEVEL:
        return stim_memory_circuit(
            code_type, d, rounds, data_p=p, clifford_p=p, measure_p=p, reset_p=p
        )
    raise ValueError(model)


def reference_logical_error_rate(
    code_type: str, d: int, model: str, p: float, rounds: int, shots: int, seed: int
) -> tuple[int, int]:
    """Return (failures, shots) for Stim sampling + PyMatching decoding."""
    import pymatching

    circuit = reference_circuit(code_type, d, model, p, rounds)
    dem = circuit.detector_error_model(decompose_errors=True)
    matching = pymatching.Matching.from_detector_error_model(dem)
    dets, obs = circuit.compile_detector_sampler(seed=seed).sample(
        shots, separate_observables=True
    )
    pred = matching.decode_batch(dets)
    return int(np.any(pred != obs, axis=1).sum()), shots
