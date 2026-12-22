# sps: log bundle guide for agents

sps turns the performance logs of a ServiceDesk Plus (SDP) log bundle into a
DuckDB database that can be queried with SQL.

## Workflow

1. `sps parse <bundle-folder> -d bundle.duckdb` reads the logs into a new
   database file. Add `--zone Area/City` (an IANA zone such as Asia/Kolkata)
   only when the bundle's own zone is missing or wrong (see Times).
   Every kind of log is read by default (`--all`). `--only` narrows it to the
   kinds named, comma-separated: `cpumemstats`, `cpumonitoring`,
   `connectiondump`, `threaddump`, `stuckthreads`, `stuckqueries`,
   `runningqueries`, `fragmentationratio`, `access`. `HealthMeter.html` is read
   either way, since it carries the zone; `--no-healthmeter` skips it.
   `--threads N` (`-j N`) caps how many files are parsed at once; the default
   is one per core.
2. `sps schema bundle.duckdb` prints every table, its row count and columns as
   JSON.
3. `sps query "<sql>" -d bundle.duckdb` runs a query and prints the result as
   JSON. `--limit` and `--offset` page through it, `--export file.csv` writes
   CSV instead.

Command output goes to stdout. Log lines go to stderr and to the folder that
`sps logs` prints, so stdout is safe to parse. Parse each bundle into a new
database file: sps does not de-duplicate, so parsing a bundle into a database
that already holds it adds its rows again.

## Times

Every `timestamp` column is UTC, in milliseconds since the Unix epoch. The logs
themselves are written in the server's local time. sps converts them with the
zone it finds in `HealthMeter.html` (the server time entry), or with `--zone`
when given, and treats them as UTC when it has neither. Other durations are in
milliseconds unless the column name says otherwise (`_ms`, `_nanos`).

## Which files are read

Only files directly inside the bundle folder are read, not subfolders. A file is
recognised by how its name starts, so rotated copies (`stuckthreads1.txt`,
`stuckthreads2.txt`, …) are all read.

| file name starts with  | tables                                                                                              |
| ---------------------- | --------------------------------------------------------------------------------------------------- |
| `cpumemstats`          | `windows_cpu_stats`, `windows_memory_stats` (Windows servers) or `linux_stats` (Linux servers)        |
| `CPUMonitoring`        | `cpumonitoring`, `cpumonitoring_stacktraces`                                                          |
| `runningqueries`       | `runningquery_pgsql`, `runningquery_mssql`, `runningquery_mssql_blocking`, `runningquery_mssql_spwho2` |
| `threaddump`           | `threaddump`, `threaddump_threads`, `threaddump_traces`                                               |
| `cd`                   | `connectiondump`, `connectiondump_stacktraces`                                                        |
| `stuckthreads`         | `stuckthread`, `stuckthread_traces`                                                                   |
| `stuckqueries`         | `stuckquery_pgsql`, `stuckquery_mssql`, `stuckquery_mssql_blocking`                                   |
| `FragmentationRatio`   | `fragmentationratio`                                                                                  |
| `HealthMeter.html`     | `healthmeter`                                                                                         |

All of these except `HealthMeter.html` end in `.txt`. Note that the `cd` prefix
matches any `.txt` file whose name starts with "cd".

**Access logs are in a folder of their own.** A bundle keeps the HTTP access
logs in a subfolder, usually named `access`. sps does not look for that folder
or care what it is called: it reads whatever folder it is given, with the same
rules as above, so point `sps parse` at the access folder itself and give it
the same database:

    sps parse <bundle-folder>/access -d bundle.duckdb --only access --zone Area/City

| file name starts with | tables       |
| --------------------- | ------------ |
| `access_log`          | `accesslogs` |

These files end in `.txt` too. Pass `--zone` here: the access folder has no
`HealthMeter.html`, so without it the access log times are read as UTC and do
not line up with the rest of the bundle.

## How the logs relate

**Incidents.** When the server hits a threshold, SDP writes one set of logs at
that moment. The triggers are high CPU (usually 90%, the threshold is shown in
HealthMeter), no managed connections left in the database pool, high memory,
and an explicit URL invocation. One incident writes:

- `cpumemstats`: the processes running, with their CPU and memory, twice about
  5 seconds apart;
- `CPUMonitoring`: the Java threads with their CPU use and state, about three
  times about 5 seconds apart;
- `runningqueries`: the queries running in the database (PostgreSQL or MS SQL);
- `threaddump`: a full Java thread dump;
- `cd` (connection dump): one entry naming the cause.

So the rows of one incident share a time window of a few seconds around the
`connectiondump` entry; match them by `timestamp`, not by any id. A
`connectiondump` row with `suppressed = true` is a trigger SDP skipped because
it had dumped shortly before, so nothing else was written for it.

**Stuck threads.** Whenever a request thread runs longer than 10 seconds, SDP
writes a `stuckthreads` entry and a snapshot of the database's queries to
`stuckqueries`. Match a stuck thread to its query snapshot by time.

**Access logs.** The server writes one `access_log` line per finished request,
independent of incidents. Use them to see the traffic around an incident or a
stuck thread: the requests in a time window, their response times and status
codes. A request is logged when it ends, so it started at about
`timestamp - span_ms`.

**The rest.** `FragmentationRatio` and `HealthMeter.html` are written at times
that do not follow a known pattern.

Threads are identified by `tid` (the Java thread id) within one snapshot; the
same `tid` in another snapshot can be the same thread, but there is no
guarantee across a restart.

**Stacks.** In every table holding stack frames, `idx` 0 is the latest frame,
the one the thread was executing, and `idx` counts up as the stack winds down
towards where the thread started.

## Tables

### cpumemstats

`windows_cpu_stats` and `windows_memory_stats` (Windows) or `linux_stats`
(Linux): one row per process per snapshot. `timestamp` identifies the snapshot;
`total`, `total_cpu` and `total_mem` are the machine's totals at that moment,
repeated on every row of the snapshot.

<!-- columns: windows_cpu_stats -->
<!-- columns: windows_memory_stats -->
<!-- columns: linux_stats -->

### CPUMonitoring

`cpumonitoring`: one row per Java thread per snapshot, with its CPU use and
state. `cpumonitoring_stacktraces`: that thread's stack in the same snapshot,
one row per frame, joined on `timestamp` and `tid`.

<!-- columns: cpumonitoring -->
<!-- columns: cpumonitoring_stacktraces -->

### runningqueries

A snapshot of the queries in the database at `timestamp`. PostgreSQL servers
fill `runningquery_pgsql` (one row per backend `pid`). MS SQL servers fill
`runningquery_mssql` (one row per `session_id`), `runningquery_mssql_blocking`
(blocking chains: `head_blocker` is the session at the head, `level` the depth
below it) and `runningquery_mssql_spwho2` (the output of `sp_who2`).

<!-- columns: runningquery_pgsql -->
<!-- columns: runningquery_mssql -->
<!-- columns: runningquery_mssql_blocking -->
<!-- columns: runningquery_mssql_spwho2 -->

### threaddump

`threaddump`: one row per dump, identified by `timestamp`.
`threaddump_threads`: every thread in that dump with its state. Its `tid` is the
Java thread id (the dump carries no native id), the same id as `tid` in the
other tables and `id` in `connectiondump_stacktraces`. For a thread
waiting on a lock, `lock` and `object` name it and `owner_tid`/`owner_name` the
thread holding it. `threaddump_traces`: the thread's stack, one row per frame,
joined on `timestamp` and `tid`; `object` is set on frames that name a lock.

<!-- columns: threaddump -->
<!-- columns: threaddump_threads -->
<!-- columns: threaddump_traces -->

### cd (connection dump)

One incident writes several `cd` log entries, and each becomes a
`connectiondump` row of its own around the same `timestamp`: the trigger (its
`cause`, or `suppressed` when skipped), the database pool's `used`, `free` and
`total` connections, and a marker row (only `timestamp` and `tid` set) for the
list of connections in use. In every row `tid` is the thread that wrote the
entry. A no-managed-connections dump can be started from several threads, so
`tid` tells concurrent dumps apart.

`connectiondump_stacktraces`: the connections in use at that moment, one row
per frame:

- `id` is the thread holding the connection and `thread_name` its name; `tid`
  is again the thread that wrote the dump.
- `start_time` is when the holder took the connection and `duration` how long
  it had held it, in milliseconds (0 when the log's value could not be read).
- The stack (`idx`, `frame`) is where the holder **took** the connection, not
  what it is doing at the dump: it is recorded once, when the connection is
  taken, and never updated. `invoked_by` is the frame that first got the
  connection. To see what a holder is doing now, look it up by `id` in the
  incident's `threaddump_threads` / `threaddump_traces`.

<!-- columns: connectiondump -->
<!-- columns: connectiondump_stacktraces -->

### stuckthreads

`stuckthread`: one row per stuck-thread event. A stuck thread is logged twice:
when it is first recorded (at 10 seconds) and when it finishes (its end event).
`timestamp` is when the event was logged and `duration` how long the thread had
been running, so it started at `timestamp - duration`. `request` is the request
it was serving and `active` how many threads were active at that event.
`stuckthread_traces`: its stack, one row per frame, joined on `timestamp` and
`tid`.

<!-- columns: stuckthread -->
<!-- columns: stuckthread_traces -->

### stuckqueries

The query snapshot taken with a stuck thread: the same shapes as the
runningqueries tables, in `stuckquery_pgsql`, `stuckquery_mssql` and
`stuckquery_mssql_blocking`.

<!-- columns: stuckquery_pgsql -->
<!-- columns: stuckquery_mssql -->
<!-- columns: stuckquery_mssql_blocking -->

### FragmentationRatio

`fragmentationratio`: one row per index per snapshot, with its fragmentation
`ratio` and size in pages.

<!-- columns: fragmentationratio -->

### HealthMeter.html

`healthmeter`: the page's entries as key/value text pairs, including the server
time that sps reads the bundle's zone from.

<!-- columns: healthmeter -->

### access_log

`accesslogs`: one row per request, from the bundle's access folder (see Which
files are read).

- `timestamp` is when the request ended, to the second.
- `user` is the SDP user id, empty when the log had none.
- `span_ms` is how long the request took, in milliseconds (the log writes
  seconds; sps keeps whole milliseconds).
- `method`, `status_code` and `uri` are the request's HTTP method, response
  status and path; `query_params` and `headers` are the logged query
  parameters and headers as text, empty when the log has `-`.
- `client_ip` and `server_ip` are IPv4 addresses stored as 32-bit integers.
  To read one as dotted text:
  `concat_ws('.', client_ip >> 24, (client_ip >> 16) & 255, (client_ip >> 8) & 255, client_ip & 255)`.
- `sent_bytes` is the response size, empty when the log has `-`.

<!-- columns: accesslogs -->

### notes

`notes`: notes a person wrote in the sps app, with the page (`route`) they
belong to. Not from the bundle.

<!-- columns: notes -->

Traces pulled from Glowroot live in the `glowroot_*` tables: `sps agents glowroot`
describes them.
