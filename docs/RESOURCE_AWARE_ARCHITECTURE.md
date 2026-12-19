# NexaCompress — Resource-aware Architecture

| | |
|---|---|
| **Status** | Implemented (`0.9.0` core enforcement; adaptive cgroup PSI throttling planned) |
| **Objective** | Bound NexaCompress's impact on the host while preserving correctness |

## 1. Non-negotiable principles

1. Correctness and data integrity take priority over throughput.
2. Memory, queue depth, chunk size, and concurrency are always bounded.
3. Large inputs are streamed; whole-file buffering is never the default.
4. Hard limits cannot be overridden by a profile or a client request.
5. Compression saves storage and bandwidth but costs CPU time and may add latency.
6. If compression does not pay for itself after overhead, the chunk is stored RAW.

## 2. Bounded pipeline

```text
Input reader
    |
Bounded input queue  <---------- backpressure ----------+
    |                                                   |
Chunker -> bounded worker pool (analyze, select, encode) |
                    |                                   |
            Reorder buffer (bounded)                    |
                    |                                   |
             NXC writer -> destination -----------------+
```

Every queue has a fixed capacity. When downstream work is slower than
input, the reader pauses instead of accumulating data. Parallelism is
limited to independent chunks, and the reorder buffer restores chunk
order before writing.

## 3. Resource dimensions

| Resource | Controls |
|---|---|
| CPU | Maximum workers, per-instance concurrency, optional lower scheduling priority |
| RAM | Memory budget, bounded buffers, LZ window and hash table limits, in-flight chunk cap |
| Queue | Bounded chunk queue, bounded job queue, admission control |
| I/O | Streaming, configurable buffer size, temporary-storage quota |
| Output | Maximum decompressed bytes, enforced while writing |
| Time | Optional deadline and cooperative cancellation |

### 3.1 Memory accounting

Accounted memory is the sum of input and output buffers, per-worker codec
state (window, hash tables, entropy tables), queued chunks, and the reorder
buffer. The pipeline computes a worst-case figure from configuration
before starting:

`peak ≈ workers × (chunk_size × k_codec + codec_state) + queue_capacity × chunk_size`

where `k_codec` is the codec's documented buffer multiplier. If the figure
exceeds the memory budget, the engine reduces workers, then queue depth,
then search depth, and refuses to start only if even the minimum
configuration does not fit. Known allocations outside this model are
documented.

**Runtime enforcement status:** `Compressor::plan_pipeline()` enforces
worker/queue scaling and rejects insufficient budgets before spawning
threads; `sync_channel` enforces backpressure; `StreamReader` enforces
`max_chunk_size`, `max_metadata_size`, and `max_total_output` while
reading/writing; `nxc-service` enforces bounded header lines (`8 KiB`),
max connections (`503`), job queue capacity (`429`), and `job_ttl`
cleanup. Linux PSI/cgroup adaptive throttling remains `Planned`.

## 4. Profiles and resource policies

The two axes are independent (see `ARCHITECTURE.md` §7).

**Compression profiles**

- `fast`: cheapest analysis, shallow match search.
- `balanced`: default compromise between size and cost.
- `max`: deepest search and widest candidate set, still inside hard limits.

**Resource policies**

| Policy | Intent | Starting values (to be benchmarked) |
|---|---|---|
| `low` | Shared or busy hosts | 1 worker, small queue, lowest memory budget |
| `normal` | General use (default) | Half of available cores, moderate budget |
| `high` | Dedicated batch hosts | All available cores, larger budget; opt-in only |

"Available" cores and memory come from the effective limits of the process
(cgroup quota on Linux, affinity mask on Windows), not from host totals.
Final values are set from benchmarks on each supported platform.

## 5. Admission control and adaptive throttling

Before accepting a job, the service checks input limits, queue capacity,
tenant quota, and free temporary storage. When capacity is exhausted it
rejects or defers with a clear retryable status (`429` or `503` with
`Retry-After`) rather than letting queues grow.

An optional adaptive controller may reduce concurrency or pause
background jobs under CPU or memory pressure (for example Linux PSI or
cgroup `memory.events`). It uses hysteresis to avoid oscillation and never
raises any value above its configured ceiling. Host metrics are signals,
not proof of spare capacity.

## 6. Failure and cancellation

- The source is never modified.
- Output goes to a temporary file in the destination directory and is
  renamed into place only after the END record is written and flushed.
- On cancellation or failure: stop scheduling chunks, discard in-flight
  work, delete temporary output, release reservations.
- A partial output is never reported as a valid archive.
- Cleanup is idempotent so that recovery after a crash or restart is safe.

## 7. Decompression safety

Untrusted input is decoded with limits on chunk size, metadata, codec
state, total output, and time. Declared sizes are untrusted until
validated. The output limit is enforced while writing. Checksum success
means integrity, not authenticity. See `SECURITY_MODEL.md`.

## 8. Observability

Per-job and aggregate metrics: bytes in and out, elapsed time, selected
codecs, queue wait, active workers, peak accounted memory, cancellations,
failures by category, and limit rejections. File contents, secrets, and
sensitive filenames are not logged by default, and metrics never expose
one tenant's data to another.

## 9. Validation matrix

Test on Linux, Windows, and Docker: low-memory and CPU-throttled
containers, slow input, slow output, full temporary storage, many small
concurrent jobs, a few large jobs, cancellation, client disconnect,
malformed files, and decompression-bomb attempts. Record peak RSS, CPU
time, throughput, queue depth, and output correctness.

A release passes only when the configured bounds hold under the
documented test conditions. "No server lag" is not measurable; each
deployment defines resource budgets and latency objectives instead.
