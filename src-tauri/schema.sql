-- DUCKDB
USE main;

SET
  preserve_insertion_order = false;

SET
  checkpoint_threshold = '10GB';

-- compressed_materialization trips an internal assertion (StringCompress)
-- when a read plans against string-column statistics that a concurrent
-- append has made stale, e.g. the Traces tab reading during an ingest.
-- GLOBAL: this batch runs on one pooled connection, the rest must see it too.
SET
  GLOBAL disabled_optimizers = 'compressed_materialization';

CREATE
OR REPLACE TYPE main.cpumonitoring_thread_state AS ENUM (
  'RUNNABLE',
  'NEW',
  'BLOCKED',
  'WAITING',
  'TIMED_WAITING',
  'TERMINATED'
);

CREATE
OR REPLACE TYPE main.thread_state AS ENUM (
  'RUNNABLE',
  'NEW',
  'BLOCKED',
  'WAITING',
  'TIMED_WAITING',
  'TERMINATED'
);

CREATE
OR REPLACE TYPE main.pgsql_state AS ENUM ('active', 'idle in transaction');

CREATE
OR REPLACE TYPE main.mssql_status AS ENUM (
  'runnable',
  'running',
  'rollback',
  'sleeping',
  'background',
  'suspended'
);

CREATE
OR REPLACE TYPE main.spwho2_status AS ENUM (
  'sleeping',
  'BACKGROUND',
  'RUNNABLE',
  'SUSPENDED',
  'DORMANT'
);

CREATE
OR REPLACE TYPE main.connectiondump_cause AS ENUM (
  'High CPU',
  'No ManagedConnections',
  'High Memory Consumption',
  'URL invocation'
);

CREATE
OR REPLACE TYPE main.glowroot_run_outcome AS ENUM ('running', 'completed', 'cancelled', 'failed');

CREATE TABLE IF NOT EXISTS main.cpumonitoring (
  tid UBIGINT NOT NULL,
  timestamp UBIGINT NOT NULL,
  cpu FLOAT NOT NULL,
  state main.cpumonitoring_thread_state NOT NULL,
  name STRING NULL,
);

CREATE TABLE IF NOT EXISTS main.cpumonitoring_stacktraces (
  tid UBIGINT NOT NULL,
  timestamp UBIGINT NOT NULL,
  idx UBIGINT NOT NULL,
  method STRING NOT NULL,
  source STRING NOT NULL,
);

CREATE TABLE IF NOT EXISTS main.windows_cpu_stats (
  timestamp UBIGINT NOT NULL,
  total FLOAT NOT NULL,
  path STRING NULL,
  cpu FLOAT NOT NULL,
  pid UBIGINT NOT NULL,
  name STRING NOT NULL,
);

CREATE TABLE IF NOT EXISTS main.windows_memory_stats (
  timestamp UBIGINT NOT NULL,
  total FLOAT NOT NULL,
  path STRING NULL,
  mem FLOAT NOT NULL,
  pid UBIGINT NOT NULL,
  name STRING NOT NULL,
);

CREATE TABLE IF NOT EXISTS main.linux_stats (
  timestamp UBIGINT NOT NULL,
  total_cpu FLOAT NOT NULL,
  total_mem FLOAT NOT NULL,
  user STRING NOT NULL,
  name STRING NOT NULL,
  pid UBIGINT NOT NULL,
  cpu FLOAT NOT NULL,
  mem FLOAT NOT NULL,
  path STRING NOT NULL,
);

CREATE TABLE IF NOT EXISTS main.stuckthread (
  timestamp UBIGINT NOT NULL,
  tid UBIGINT NOT NULL,
  duration UBIGINT NOT NULL,
  name STRING NOT NULL,
  request STRING NULL,
  active UBIGINT NULL,
);

CREATE TABLE IF NOT EXISTS main.stuckthread_traces (
  timestamp UBIGINT NOT NULL,
  tid UBIGINT NOT NULL,
  idx UBIGINT NOT NULL,
  method STRING NOT NULL,
  source STRING NOT NULL,
);

CREATE TABLE IF NOT EXISTS main.stuckquery_pgsql (
  timestamp UBIGINT NOT NULL,
  pid UBIGINT NOT NULL,
  query_time UBIGINT NULL,
  txn_time UBIGINT NULL,
  db_name STRING NOT NULL,
  state main.pgsql_state NOT NULL,
  waiting BOOLEAN NOT NULL,
  query STRING NOT NULL,
  state_change UBIGINT NOT NULL,
  application_name STRING NULL,
  client_addr UINTEGER NULL,
  client_host STRING NULL,
  client_port USMALLINT NULL,
);

CREATE TABLE IF NOT EXISTS main.stuckquery_mssql (
  timestamp UBIGINT NOT NULL,
  session_id UBIGINT NOT NULL,
  status main.mssql_status NOT NULL,
  txn_id UBIGINT NOT NULL,
  blocked_by UBIGINT NOT NULL,
  wait_type STRING NULL,
  wait_resource STRING NULL,
  wait_time_ms UBIGINT NOT NULL,
  cpu_time_ms UBIGINT NOT NULL,
  logical_reads UBIGINT NOT NULL,
  reads UBIGINT NOT NULL,
  writes UBIGINT NOT NULL,
  elapsed UBIGINT NOT NULL,
  statement STRING NOT NULL,
  command_text STRING NOT NULL,
  command STRING NOT NULL,
  login STRING NOT NULL,
  host STRING NOT NULL,
  db STRING NOT NULL,
  program STRING NOT NULL,
  host_process UBIGINT NOT NULL,
  last_request_end UBIGINT NOT NULL,
  login_time UBIGINT NOT NULL,
  open_txn UBIGINT NOT NULL,
);

CREATE TABLE IF NOT EXISTS main.stuckquery_mssql_blocking (
  timestamp UBIGINT NOT NULL,
  head_blocker UBIGINT NOT NULL,
  session_id UBIGINT NOT NULL,
  txn_id UBIGINT NOT NULL,
  blocking_session_id UBIGINT NOT NULL,
  wait_type STRING NULL,
  wait_duration UBIGINT NOT NULL,
  wait_resource STRING NULL,
  statement_start_offset BIGINT NOT NULL,
  statement_end_offset BIGINT NOT NULL,
  plan_handle STRING NOT NULL,
  sql_handle STRING NOT NULL,
  most_recent_sql_handle STRING NOT NULL,
  level UBIGINT NOT NULL,
  blocker_query_or_most_recent_query STRING NOT NULL,
);

CREATE TABLE IF NOT EXISTS main.connectiondump (
  timestamp UBIGINT NOT NULL,
  tid UBIGINT NOT NULL,
  used UBIGINT NULL,
  free UBIGINT NULL,
  total UBIGINT NULL,
  cause main.connectiondump_cause NULL,
  suppressed BOOLEAN NULL,
);

CREATE TABLE IF NOT EXISTS main.connectiondump_stacktraces (
  timestamp UBIGINT NOT NULL,
  tid UBIGINT NOT NULL,
  duration UBIGINT NOT NULL,
  start_time UBIGINT NOT NULL,
  idx UBIGINT NOT NULL,
  frame STRING NOT NULL,
  id UBIGINT NOT NULL,
  invoked_by STRING NULL,
  thread_name STRING NOT NULL
);

CREATE TABLE IF NOT EXISTS main.threaddump (timestamp UBIGINT NOT NULL,);

CREATE TABLE IF NOT EXISTS main.threaddump_threads (
  timestamp UBIGINT NOT NULL,
  tid UBIGINT NOT NULL,
  name STRING NOT NULL,
  state main.thread_state NOT NULL,
  object STRING NULL,
  lock STRING NULL,
  owner_tid UBIGINT NULL,
  owner_name STRING NULL
);

CREATE TABLE IF NOT EXISTS main.threaddump_traces (
  timestamp UBIGINT NOT NULL,
  tid UBIGINT NOT NULL,
  idx UBIGINT NOT NULL,
  method STRING NULL,
  source STRING NULL,
  object STRING NULL,
);

CREATE TABLE IF NOT EXISTS main.runningquery_pgsql (
  timestamp UBIGINT NOT NULL,
  pid UBIGINT NOT NULL,
  query_time UBIGINT NULL,
  txn_time UBIGINT NULL,
  db_name STRING NOT NULL,
  state main.pgsql_state NOT NULL,
  waiting BOOLEAN NOT NULL,
  query STRING NOT NULL,
  state_change UBIGINT NOT NULL,
  application_name STRING NULL,
  client_addr UINTEGER NULL,
  client_host STRING NULL,
  client_port USMALLINT NULL,
);

CREATE TABLE IF NOT EXISTS main.runningquery_mssql (
  timestamp UBIGINT NOT NULL,
  session_id UBIGINT NOT NULL,
  status main.mssql_status NOT NULL,
  txn_id UBIGINT NOT NULL,
  blocked_by UBIGINT NOT NULL,
  wait_type STRING NULL,
  wait_resource STRING NULL,
  wait_time_ms UBIGINT NOT NULL,
  cpu_time_ms UBIGINT NOT NULL,
  logical_reads UBIGINT NOT NULL,
  reads UBIGINT NOT NULL,
  writes UBIGINT NOT NULL,
  elapsed UBIGINT NOT NULL,
  statement STRING NOT NULL,
  command_text STRING NOT NULL,
  command STRING NOT NULL,
  login STRING NOT NULL,
  host STRING NOT NULL,
  db STRING NOT NULL,
  program STRING NOT NULL,
  host_process UBIGINT NOT NULL,
  last_request_end UBIGINT NOT NULL,
  login_time UBIGINT NOT NULL,
  open_txn UBIGINT NOT NULL,
);

CREATE TABLE IF NOT EXISTS main.runningquery_mssql_blocking (
  timestamp UBIGINT NOT NULL,
  head_blocker UBIGINT NOT NULL,
  session_id UBIGINT NOT NULL,
  txn_id UBIGINT NOT NULL,
  blocking_session_id UBIGINT NOT NULL,
  wait_type STRING NULL,
  wait_duration UBIGINT NOT NULL,
  wait_resource STRING NULL,
  statement_start_offset BIGINT NOT NULL,
  statement_end_offset BIGINT NOT NULL,
  plan_handle STRING NOT NULL,
  sql_handle STRING NOT NULL,
  most_recent_sql_handle STRING NOT NULL,
  level UBIGINT NOT NULL,
  blocker_query_or_most_recent_query STRING NOT NULL,
);

CREATE TABLE IF NOT EXISTS main.runningquery_mssql_spwho2 (
  timestamp UBIGINT NOT NULL,
  spid UBIGINT NOT NULL,
  status main.spwho2_status NOT NULL,
  login STRING NOT NULL,
  hostname STRING NULL,
  blocked_by UBIGINT NULL,
  dbname STRING NOT NULL,
  command STRING NOT NULL,
  cputime UBIGINT NOT NULL,
  diskio UBIGINT NOT NULL,
  lastbatch UBIGINT NOT NULL,
  program_name STRING NULL,
  request_id UBIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS main.notes (
  created_at UBIGINT PRIMARY KEY,
  updated_at UBIGINT NOT NULL,
  text STRING NOT NULL,
  route STRING NOT NULL,
);

CREATE TABLE IF NOT EXISTS main.healthmeter (key STRING NOT NULL, val STRING NULL,);

CREATE TABLE IF NOT EXISTS main.fragmentationratio (
  timestamp UBIGINT NOT NULL,
  schema STRING NOT NULL,
  table_name STRING NOT NULL,
  index_name STRING NOT NULL,
  ratio FLOAT NOT NULL,
  page_count UBIGINT NOT NULL,
);

CREATE SEQUENCE IF NOT EXISTS glowroot_runs_seq;

-- One row per Glowroot ingest run. Small and updated in place, so it keeps its key.
-- `options` is the JSON text of the run's options, a plain string so that opening
-- a database never depends on DuckDB's JSON extension being installed.
CREATE TABLE IF NOT EXISTS main.glowroot_runs (
  id UBIGINT PRIMARY KEY DEFAULT nextval ('glowroot_runs_seq'),
  collector_url STRING NOT NULL,
  agent_rollup_id STRING NOT NULL,
  started_at UBIGINT NOT NULL,
  finished_at UBIGINT NULL,
  outcome main.glowroot_run_outcome NOT NULL,
  total UBIGINT NOT NULL,
  stored UBIGINT NOT NULL,
  failed UBIGINT NOT NULL,
  message STRING NULL,
  options STRING NOT NULL,
);

-- The trace tables only ever append, so they carry no keys or indices, which
-- would slow every insert. Every child row starts with `trace_key`, a number that
-- grows with each stored trace, and a trace's rows are written together: DuckDB's
-- per-row-group min/max then lets `WHERE trace_key = ?` skip nearly every group,
-- which a random hex trace id could not. Times are epoch milliseconds (UTC),
-- durations nanoseconds, as Glowroot sends them. The *_exception, detail,
-- location_stack and tree columns hold JSON text.
CREATE TABLE IF NOT EXISTS main.glowroot_traces (
  trace_key UBIGINT NOT NULL,
  run_id UBIGINT NOT NULL,
  agent_id STRING NOT NULL,
  trace_id STRING NOT NULL,
  agent_display STRING NULL,
  transaction_type STRING NOT NULL,
  transaction_name STRING NOT NULL,
  headline STRING NOT NULL,
  user_name STRING NULL,
  start_time UBIGINT NOT NULL,
  capture_time UBIGINT NOT NULL,
  duration_nanos UBIGINT NOT NULL,
  is_partial BOOLEAN NOT NULL,
  is_async BOOLEAN NOT NULL,
  error_message STRING NULL,
  error_exception STRING NULL,
  main_cpu_nanos BIGINT NULL,
  main_blocked_nanos BIGINT NULL,
  main_waited_nanos BIGINT NULL,
  main_allocated_bytes BIGINT NULL,
  aux_cpu_nanos BIGINT NULL,
  aux_blocked_nanos BIGINT NULL,
  aux_waited_nanos BIGINT NULL,
  aux_allocated_bytes BIGINT NULL,
  entry_count UBIGINT NOT NULL,
  entry_limit_exceeded BOOLEAN NOT NULL,
  query_count UBIGINT NOT NULL,
  query_limit_exceeded BOOLEAN NOT NULL,
  main_profile_samples UBIGINT NOT NULL,
  main_profile_limit_exceeded BOOLEAN NOT NULL,
  aux_profile_samples UBIGINT NOT NULL,
  aux_profile_limit_exceeded BOOLEAN NOT NULL,
  entries_existence STRING NOT NULL,
  queries_existence STRING NOT NULL,
  profile_existence STRING NOT NULL,
  location_stack STRING NULL,
  detail STRING NULL,
  -- false when only the header was fetched (headers mode): the child tables
  -- then hold nothing for this trace, whatever the *_existence columns say
  details_fetched BOOLEAN NOT NULL,
);

-- Every point a points-mode run listed: enough to choose traces and fetch them
-- one at a time. Listing the same window again adds only new points.
CREATE TABLE IF NOT EXISTS main.glowroot_points (
  run_id UBIGINT NOT NULL,
  agent_id STRING NOT NULL,
  trace_id STRING NOT NULL,
  transaction_type STRING NOT NULL,
  capture_time UBIGINT NOT NULL,
  duration_nanos UBIGINT NOT NULL,
  slow BOOLEAN NOT NULL,
  error BOOLEAN NOT NULL,
  check_live_traces BOOLEAN NOT NULL,
);

CREATE TABLE IF NOT EXISTS main.glowroot_trace_attributes (
  trace_key UBIGINT NOT NULL,
  name STRING NOT NULL,
  value STRING NOT NULL,
);

-- The timer tree flattened in pre-order: `idx` is the position within its `kind`
-- (main, aux or async), `parent_idx` the parent's position (NULL at a root).
CREATE TABLE IF NOT EXISTS main.glowroot_trace_timers (
  trace_key UBIGINT NOT NULL,
  idx UINTEGER NOT NULL,
  parent_idx UINTEGER NULL,
  depth UINTEGER NOT NULL,
  kind STRING NOT NULL,
  name STRING NOT NULL,
  total_nanos UBIGINT NOT NULL,
  timer_count UBIGINT NOT NULL,
  extended BOOLEAN NOT NULL,
);

-- Entries flattened the same way. An entry has either a message or a query
-- (prefix, text_key, suffix); `text_key` joins to glowroot_query_texts.
CREATE TABLE IF NOT EXISTS main.glowroot_trace_entries (
  trace_key UBIGINT NOT NULL,
  idx UINTEGER NOT NULL,
  parent_idx UINTEGER NULL,
  depth UINTEGER NOT NULL,
  start_offset_nanos UBIGINT NOT NULL,
  duration_nanos UBIGINT NOT NULL,
  message STRING NULL,
  text_key STRING NULL,
  prefix STRING NULL,
  suffix STRING NULL,
  error_message STRING NULL,
  error_exception STRING NULL,
  location_stack STRING NULL,
  detail STRING NULL,
);

CREATE TABLE IF NOT EXISTS main.glowroot_trace_queries (
  trace_key UBIGINT NOT NULL,
  query_type STRING NOT NULL,
  text_key STRING NULL,
  total_nanos UBIGINT NOT NULL,
  execution_count UBIGINT NOT NULL,
  total_rows BIGINT NULL,
);

-- Every distinct query text once. `text_key` is Glowroot's SHA-1 of the full text,
-- or, for short texts it sends inline, "~" plus a local hash of the text.
-- `truncated` is set when the full text could not be fetched.
CREATE TABLE IF NOT EXISTS main.glowroot_query_texts (
  text_key STRING NOT NULL,
  full_text STRING NOT NULL,
  truncated BOOLEAN NOT NULL,
);

CREATE TABLE IF NOT EXISTS main.glowroot_trace_profiles (
  trace_key UBIGINT NOT NULL,
  kind STRING NOT NULL,
  sample_count UBIGINT NOT NULL,
  tree STRING NOT NULL,
);

CREATE
OR REPLACE TYPE main.text_encoding AS ENUM ('UTF-8', 'UTF-16', 'UTF-32', 'ASCII');

CREATE
OR REPLACE TYPE main.http_method AS ENUM (
  'GET',
  'QUERY',
  'HEAD',
  'CONNECT',
  'OPTIONS',
  'POST',
  'DELETE',
  'PATCH',
  'PUT',
  'TRACE'
);

CREATE TABLE IF NOT EXISTS main.accesslogs (
  timestamp UBIGINT NOT NULL,
  user UBIGINT NULL,
  span_ms UBIGINT NOT NULL,
  method main.http_method NOT NULL,
  encoding main.text_encoding NOT NULL,
  status_code USMALLINT NOT NULL,
  uri STRING NOT NULL,
  client_ip UINTEGER NOT NULL,
  server_ip UINTEGER NOT NULL,
  sent_bytes UINTEGER NULL,
  query_params STRING NULL,
  headers STRING NULL,
);
