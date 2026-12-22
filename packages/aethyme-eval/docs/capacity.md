# Independent host observations and simulated reader capacity

The audit compares a host-owned expectation stream against the runtime observations.
Create expectations outside the measured process and outside its log collection.
Allocate an opaque invocation ID at dispatch, append the stages expected for each
invocation, and retain known terminal outcomes even for silent hooks or calls
that produce no log. An absent observation remains in the denominator.

Each line in the host and normalized observation JSONL contains only five fields.

```json
{"invocation_id":"random-unique-id","surface":"hook.UserPromptSubmit","stage":"terminal","ts_ms":12345,"outcome":"silent"}
```

Allowed surfaces are `hook.UserPromptSubmit`, `hook.SessionStart`, `knowledge`,
`broker` and `reader`. Stages are dispatch, queue, service, delivery, followup
and terminal. Outcomes are ok, partial, silent, stale, refused, failed,
cancelled, invalid, timeout, dropped, unavailable and unknown. Timestamps use the
same clock domain in milliseconds. The host timestamps define the earliest
expected arrival, and the grace interval defines the latest acceptable arrival.
Legacy runtime terminal logs can be joined using a unique `knowledge_trace` per
invocation. A launcher trace reused across multiple calls cannot provide that
guarantee. Stage-level records must be independently instrumented.

```sh
python -m aethyme_eval.retrieval.host_audit host.jsonl observed.jsonl --grace-ms 1000
```

Both coverage and unambiguous coverage are reported alongside duplicates,
late, early, unexpected, missing and malformed observations. Stage timings
use only unambiguous matching endpoints and keep potentially overlapping
intervals separate. Output contains fixed aggregate labels and counts only.
Keep raw streams local, restrict access to the evaluator, use short-lived
opaque random IDs, and remove raw traces after seven days and aggregate
trends after 90 days under the proposed retention policy. Actual automated
rotation and interrupted-write safety must be validated before enabling
retention automation.

## Capacity simulation

Use the frozen collector inputs and a reference result from the same
executable and revision. Workload is open-loop, with the specified arrival
rate spread uniformly across a rotating set of client identities.

```sh
python scripts/capacity.py manifest.json reference.json /path/to/aethyme /path/to/playground \
  --clients 100 --workers 1 --rounds 1 --arrival-rate 100 --queue-cap 100 \
  --wall-seconds 30 --cpu-seconds 60 --rss-mib 1024 --io-mib 1024 --disk-mib 256
```

Repeat with 100, 250, 500 or 1,000 simulated clients, one or two persistent
readers, and progressively varied arrival rates. At most two reader processes
are launched at once. Queue saturation drops arrivals immediately. A resource
stop prevents new admission, cancels remaining queued work and preserves
aggregate results. Individual reader calls have bounded timeouts. Failed
readers are closed and restarted before serving another job. A successful
subsequent verification counts as recovery.

Replies are verified against frozen status, ordered citations and revision.
The output includes counts for every planned job, service/queue/total
p50/p95/p99, verified throughput, Jain fairness of per-client verified
completion fractions, and recovery counts. Report the workload and caps
alongside outcomes. Queue and total times start at the scheduled arrival,
including scheduler delay. Service timing includes startup or recovery
where required.

Process-tree resource ceilings are sampled and enforce stops on admission,
not instantaneous operating system quotas. RSS sums live resident pages
and can count shared pages more than once. CPU combines live descendant
CPU with evaluator CPU and reaped child CPU. I/O uses sampled process
physical bytes where available, including macOS proc_pid_rusage and Linux
/proc; short-lived children may be missed. Disk growth is measured at
the repository's volume and can reflect concurrent processes. A missing
I/O measurement is surfaced as a cap stop. Shutdown can extend past a cap
while the bounded in-flight request closes. Report these limitations and
collect real isolation, recovery and host-cohort evidence separately.

Sampling runs outside the dispatch loop. Dispatch time measures the delay from
the scheduled arrival until enqueue, queue time starts at enqueue, and total
time starts at the scheduled arrival. Quantiles from separate phases do not
add. On macOS, the evaluator reads its own descendant tree and Mach clock
conversion with libproc. It retains the last I/O high-water mark if an
already sampled child exits mid-sample. An unmeasured child or an unavailable
counter still stops the workload. On other supported hosts, the sampler
uses the system process table and procfs accounting.
