# Knowledge scale diagnostics (#2466)

From this directory run `python3 -B -m unittest test_knowledge_profiles` and
`AETHYME_KNOWLEDGE_M1=1 python3 -B knowledge_profiles.py --simulate`.
The latter streams a local JSON manifest. Replay the same script digest,
Python version and seed. All 182 cases are discrete events in one process,
including the 1,000-client cases. No benchmark or provider runs locally.

The model pins a 128 MiB / 64 MiB disk envelope and two service lanes.
Cold requests pay 10 ms setup. A hot node serializes, disjoint hierarchies
can use both lanes, and the memory case constrains admission to one lane
with an 8 ms paging penalty. Slow disk costs 80 ms per 4 KiB. Offline
clients do not enter the queue. Fairness uses Jain's index on 1/(1+wait_ms)
with zero for unserved active clients. Quantiles cover served clients only.
Warn at 5 s queued, stop before dispatch above 30 s, cap rebases at four,
and refuse admission without space or capacity. An interrupted sample
retains its denominator. Null measurements must remain unknown.

The existing product performance workflow can run both the simulation
and a separate single/pair submit diagnostic **only** on hosted CI after
M0 qualification and explicit repository variable opt-in. The diagnostic
uses its own local Playground repositories, isolated environment, binary
digest, fixed seed commits and command bounds. It requires two CPUs,
2 GiB available memory and 1 GiB free disk. The hosted runner provides
isolation and disposes of the private directory on exit, including
interruption. No raw receipts are uploaded by this step. Unset the
variable to disable. Never extrapolate pair overlap to concurrent broker
execution. Physical resource attribution and large live populations remain
unqualified until separately measured.
