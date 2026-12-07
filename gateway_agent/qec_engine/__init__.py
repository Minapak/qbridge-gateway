"""Q-Bridge QEC engine — real decoders for repetition and rotated surface codes.

Self-contained (numpy, stim, pymatching; no app imports) so the same files
run inside bridge-service (``app/qec_engine``) and qbridge-gateway
(``gateway_agent/qec_engine``). ``ENGINE_VERSION`` and ``MANIFEST.sha256``
pin the two copies together.

Public API:
    simulate(...)          memory experiment → JSON-ready dict
    decode_grid(...)       one syndrome grid → corrections
    build_experiment(...)  (graph, sampler) for tests / scripts
    make_decoder(...)      mwpm | union_find | lookup
"""

ENGINE_VERSION = "1.0.0"

from .codes import (
    CODE_REPETITION,
    CODE_SURFACE,
    SUPPORTED_CODES,
    SUPPORTED_DISTANCES,
    build_code,
    repetition_code,
    rotated_surface_code,
)
from .decoders import (
    DECODER_LOOKUP,
    DECODER_MWPM,
    DECODER_UNION_FIND,
    SUPPORTED_DECODERS,
    DecoderUnavailable,
    LookupDecoder,
    MWPMDecoder,
    PythonUnionFindCore,
    UnionFindDecoder,
    make_decoder,
)
from .experiments import (
    MODEL_CIRCUIT_LEVEL,
    MODEL_CODE_CAPACITY,
    MODEL_PHENOMENOLOGICAL,
    SUPPORTED_MODELS,
    build_experiment,
    derive_seed,
    run,
    simulate,
    stim_memory_circuit,
    wilson_interval,
)
from .graph import BOUNDARY, DecodingGraph, Edge, graph_from_dem
from .syndrome import decode_grid

__all__ = [
    "BOUNDARY",
    "CODE_REPETITION",
    "CODE_SURFACE",
    "DECODER_LOOKUP",
    "DECODER_MWPM",
    "DECODER_UNION_FIND",
    "ENGINE_VERSION",
    "MODEL_CIRCUIT_LEVEL",
    "MODEL_CODE_CAPACITY",
    "MODEL_PHENOMENOLOGICAL",
    "SUPPORTED_CODES",
    "SUPPORTED_DECODERS",
    "SUPPORTED_DISTANCES",
    "SUPPORTED_MODELS",
    "DecoderUnavailable",
    "DecodingGraph",
    "Edge",
    "LookupDecoder",
    "MWPMDecoder",
    "PythonUnionFindCore",
    "UnionFindDecoder",
    "build_code",
    "build_experiment",
    "decode_grid",
    "derive_seed",
    "graph_from_dem",
    "make_decoder",
    "repetition_code",
    "rotated_surface_code",
    "run",
    "simulate",
    "stim_memory_circuit",
    "wilson_interval",
]
