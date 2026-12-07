//
//  sq_qplane.h
//  sq-qplane C ABI surface for Swift (import sq_qplane via module.modulemap).
//  All functions are thread-compatible: distinct handles may be used from
//  distinct threads; one handle must not be used concurrently.
//  Qubit order: little-endian (qubit 0 = least-significant bit).
//

#ifndef SQ_QPLANE_H
#define SQ_QPLANE_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct SQPStateVector SQPStateVector;
typedef struct SQPDecoder SQPDecoder;

typedef struct {
    double real;
    double imag;
} SQPComplex;

typedef struct {
    uint64_t shots;
    uint64_t logical_errors;
    double logical_error_rate;
    double std_error;
    uint32_t num_detectors;
    uint32_t num_edges;
} SQPExperimentResult;

const char* sqp_version(void);
uint32_t sqp_max_statevector_qubits(void);
/// Bell pair + d=3 surface-code single-fault check. 1 = pass, 0 = fail.
int32_t sqp_self_test(void);

/// Free a string returned by this library.
void sqp_string_free(char* s);

/* ---- state vector (<= sqp_max_statevector_qubits()) ---- */
/// NULL if num_qubits exceeds the cap or memory is short.
SQPStateVector* sqp_sv_create(uint32_t num_qubits);
void sqp_sv_destroy(SQPStateVector* sv);
uint32_t sqp_sv_num_qubits(const SQPStateVector* sv);
size_t sqp_sv_len(const SQPStateVector* sv);
/// gate: IR name ("H", "CX", "ROT_Z", "U3", ...). 0 on success, -1 on error.
int32_t sqp_sv_apply(SQPStateVector* sv, const char* gate, const uint32_t* qubits, size_t num_qubits, const double* params, size_t num_params);
/// Run a whole unitary program (OpenQASM 3 when is_qasm != 0, else IR text).
/// Returns 0 on success; on error -1 and *error (if non-NULL) is set to a string to free with sqp_string_free.
int32_t sqp_sv_run_program(SQPStateVector* sv, const char* program, int32_t is_qasm, char** error);
/// Copy amplitudes into out (out_len >= sqp_sv_len). 0 on success.
int32_t sqp_sv_copy_amplitudes(const SQPStateVector* sv, SQPComplex* out, size_t out_len);

/* ---- QEC ---- */
/// basis: 0 = Z, 1 = X. noise: 0 none, 1 code capacity, 2 phenomenological, 3 circuit-level.
/// Returns Stim-dialect circuit text (free with sqp_string_free) or NULL.
char* sqp_generate_surface_code(uint32_t d, uint32_t rounds, uint32_t basis, uint32_t noise, double p);
char* sqp_generate_repetition_code(uint32_t d, uint32_t rounds, uint32_t noise, double p);
/// Frame-sample `shots`, decode with Union-Find, count logical errors. 0 on success.
int32_t sqp_memory_experiment(const char* circuit, uint32_t shots, uint64_t seed, SQPExperimentResult* out);

/// Union-Find decoder built from a circuit's detector error model.
SQPDecoder* sqp_decoder_create(const char* circuit, char** error);
void sqp_decoder_destroy(SQPDecoder* dec);
uint32_t sqp_decoder_num_detectors(const SQPDecoder* dec);
/// Fired detector indices -> predicted observable mask (bit k = observable k).
uint64_t sqp_decoder_decode(SQPDecoder* dec, const uint32_t* fired, size_t num_fired);

#ifdef __cplusplus
}
#endif

#endif /* SQ_QPLANE_H */
