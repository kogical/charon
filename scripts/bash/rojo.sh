#!/usr/bin/env bash
# Supervised `rojo serve` of the Styx place (bench/) inside a tmux session, built to be driven
# by AI agents. Run through `just bench-rojo <command>`.
#
#   rojo.sh start      Start rojo serve in tmux (auto-restarts on crash)
#   rojo.sh stop       Stop the session
#   rojo.sh restart    Stop + start (clears a crash-loop "failed" state)
#   rojo.sh status     One-line health report (exit codes below)
#   rojo.sh watch      Block until rojo becomes unhealthy or crashes, then exit non-zero.
#                      Agents: run this as a BACKGROUND command; its exit is your alert.
#   rojo.sh logs [N]   Last N lines of rojo output (default 40)
#   rojo.sh events [N] Last N supervisor events (starts, crashes, restarts)
#   rojo.sh attach     Attach to the tmux session (humans)
#
# status / watch exit codes:
#   0 healthy   1 not running   2 running but HTTP API not responding   3 crash loop, supervisor gave up
#
# After any restart, the Studio Rojo plugin must be reconnected by a human (click Connect).
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# The Rojo project lives in bench/; rojo serve runs there.
ROOT_DIR="$REPO_DIR/bench"
SELF="$REPO_DIR/scripts/bash/rojo.sh"
cd "$ROOT_DIR"

SESSION="${ROJO_TMUX_SESSION:-charon-styx-rojo}"
STATE_DIR="$REPO_DIR/.cache/rojo"
LOG_FILE="$STATE_DIR/serve.log"
EVENTS_FILE="$STATE_DIR/events.log"
STOP_FLAG="$STATE_DIR/stop"
FAILED_FLAG="$STATE_DIR/failed"
PROJECT_FILE="default.project.json"

MAX_CRASHES=5        # crashes allowed within CRASH_WINDOW before giving up
CRASH_WINDOW=60      # seconds
WATCH_INTERVAL=3     # seconds between health polls in `watch`
UNHEALTHY_GRACE=3    # consecutive failed polls before `watch` alerts

mkdir -p "$STATE_DIR"

port() {
	local p=""
	if command -v jq >/dev/null 2>&1; then
		p="$(jq -r '.servePort // empty' "$PROJECT_FILE" 2>/dev/null || true)"
	fi
	echo "${ROJO_PORT:-${p:-34872}}"
}

now() { date '+%Y-%m-%d %H:%M:%S'; }
log_event() { echo "[$(now)] $*" >>"$EVENTS_FILE"; }

session_alive() { tmux has-session -t "=$SESSION" 2>/dev/null; }
api_ok() { curl -fs -m 2 "http://localhost:$(port)/api/rojo" >/dev/null 2>&1; }

# PIDs of `rojo serve` processes whose cwd is this project (Linux /proc).
project_rojo_pids() {
	local pid
	for pid in $(pgrep -f 'rojo serve' 2>/dev/null || true); do
		[[ "$(readlink "/proc/$pid/cwd" 2>/dev/null || true)" == "$ROOT_DIR" ]] && echo "$pid"
	done
}

restart_count() {
	local n
	n="$(grep -c 'restarting' "$EVENTS_FILE" 2>/dev/null || true)"
	echo "${n:-0}"
}

# Runs inside tmux. Loops rojo serve, restarting on crash with backoff.
cmd_supervise() {
	rm -f "$STOP_FLAG" "$FAILED_FLAG"
	local -a crashes=()
	log_event "supervisor started (port $(port))"
	while true; do
		log_event "rojo serve starting"
		echo "===== [$(now)] rojo serve starting =====" >>"$LOG_FILE"
		set +e
		rojo serve "$PROJECT_FILE" --port "$(port)" 2>&1 | tee -a "$LOG_FILE"
		local code=${PIPESTATUS[0]}
		set -e

		if [[ -f "$STOP_FLAG" ]]; then
			log_event "rojo serve stopped by request (exit $code)"
			break
		fi

		local t
		t=$(date +%s)
		crashes+=("$t")
		local recent=()
		for c in "${crashes[@]}"; do
			((t - c < CRASH_WINDOW)) && recent+=("$c")
		done
		crashes=("${recent[@]}")

		local tail_line
		tail_line="$(grep -iE 'panic|error' "$LOG_FILE" | tail -n 1 || true)"
		log_event "CRASH: rojo serve exited with code $code${tail_line:+ — $tail_line}"

		if ((${#crashes[@]} >= MAX_CRASHES)); then
			log_event "FAILED: $MAX_CRASHES crashes within ${CRASH_WINDOW}s; giving up. Fix the cause, then just bench-rojo restart"
			touch "$FAILED_FLAG"
			echo "Supervisor gave up after repeated crashes. See $EVENTS_FILE"
			# Keep the pane open so the output stays inspectable via attach.
			exec bash
		fi

		local delay=$((2 ** (${#crashes[@]} - 1)))
		log_event "restarting in ${delay}s (crash ${#crashes[@]}/$MAX_CRASHES in window)"
		sleep "$delay"
	done
}

cmd_start() {
	command -v tmux >/dev/null || { echo "tmux not installed"; exit 1; }
	command -v rojo >/dev/null || { echo "rojo not on PATH (run: rokit install)"; exit 1; }

	if session_alive; then
		echo "Already running in tmux session '$SESSION'."
		cmd_status || true
		return 0
	fi

	local stray
	stray="$(project_rojo_pids | tr '\n' ' ')"
	if [[ -n "${stray// /}" ]]; then
		if [[ "${1:-}" == "--takeover" ]]; then
			echo "Stopping unmanaged rojo serve for this project: $stray"
			# shellcheck disable=SC2086
			kill $stray 2>/dev/null || true
			sleep 1
		else
			echo "An unmanaged 'rojo serve' for this project is already running (pid: $stray)."
			echo "Re-run with: just bench-rojo start --takeover"
			exit 1
		fi
	fi

	tmux new-session -d -s "$SESSION" -c "$ROOT_DIR" "'$SELF' _supervise"

	local i
	for i in $(seq 1 20); do
		if api_ok; then
			echo "rojo serve is up on port $(port) (tmux session '$SESSION')."
			echo "In Studio: Rojo plugin -> Connect."
			return 0
		fi
		sleep 0.5
	done
	echo "Started tmux session '$SESSION' but the Rojo API isn't responding yet."
	cmd_logs 20
	exit 2
}

cmd_stop() {
	if ! session_alive; then
		echo "Not running."
		return 0
	fi
	touch "$STOP_FLAG"
	tmux send-keys -t "=$SESSION" C-c 2>/dev/null || true
	sleep 1
	tmux kill-session -t "=$SESSION" 2>/dev/null || true
	log_event "session stopped"
	echo "Stopped."
}

cmd_restart() {
	cmd_stop
	rm -f "$FAILED_FLAG"
	log_event "manual restart requested"
	cmd_start "$@"
}

# Prints one line; returns the exit code documented at the top.
cmd_status() {
	if [[ -f "$FAILED_FLAG" ]]; then
		echo "FAILED: crash loop, supervisor gave up. Last events:"
		tail -n 5 "$EVENTS_FILE" 2>/dev/null || true
		echo "Fix the cause (just bench-rojo logs), then just bench-rojo restart"
		return 3
	fi
	if ! session_alive; then
		if [[ -n "$(project_rojo_pids)" ]]; then
			echo "NOT MANAGED: rojo serve is running outside tmux. Use: just bench-rojo start --takeover"
		else
			echo "NOT RUNNING: start with just bench-rojo start"
		fi
		return 1
	fi
	if api_ok; then
		echo "HEALTHY: rojo serve on port $(port), tmux session '$SESSION', $(restart_count) auto-restart(s) logged."
		return 0
	fi
	echo "UNHEALTHY: session up but Rojo API on port $(port) not responding (may be restarting). Last events:"
	tail -n 3 "$EVENTS_FILE" 2>/dev/null || true
	return 2
}

# Blocks while healthy. Exits with the status code on the first problem
# (or exits 4 if a crash+auto-restart happened, since Studio must reconnect).
cmd_watch() {
	local baseline bad=0 code
	baseline="$(wc -l <"$EVENTS_FILE" 2>/dev/null || echo 0)"
	cmd_status >/dev/null || {
		code=$?
		cmd_status || true
		return "$code"
	}
	echo "Watching rojo serve (poll every ${WATCH_INTERVAL}s)..."
	while true; do
		sleep "$WATCH_INTERVAL"
		if grep -q 'CRASH' <(tail -n +"$((baseline + 1))" "$EVENTS_FILE" 2>/dev/null); then
			# Give the supervisor a moment to come back up before reporting.
			sleep 4
			echo "ALERT: rojo serve crashed. New events:"
			tail -n +"$((baseline + 1))" "$EVENTS_FILE"
			set +e
			cmd_status
			code=$?
			set -e
			if ((code == 0)); then
				echo "It auto-restarted. Ask the human to reconnect the Rojo plugin in Studio."
				return 4
			fi
			return "$code"
		fi
		set +e
		cmd_status >/dev/null
		code=$?
		set -e
		if ((code == 0)); then
			bad=0
			continue
		fi
		bad=$((bad + 1))
		if ((code != 2 || bad >= UNHEALTHY_GRACE)); then
			echo "ALERT:"
			cmd_status || true
			return "$code"
		fi
	done
}

cmd_logs() { tail -n "${1:-40}" "$LOG_FILE" 2>/dev/null || echo "(no log yet)"; }
cmd_events() { tail -n "${1:-20}" "$EVENTS_FILE" 2>/dev/null || echo "(no events yet)"; }
cmd_attach() { exec tmux attach -t "=$SESSION"; }

case "${1:-status}" in
start) shift; cmd_start "$@" ;;
stop) cmd_stop ;;
restart) shift; cmd_restart "$@" ;;
status) cmd_status ;;
watch) cmd_watch ;;
logs) cmd_logs "${2:-40}" ;;
events) cmd_events "${2:-20}" ;;
attach) cmd_attach ;;
_supervise) cmd_supervise ;;
-h | --help | help) sed -n '2,18p' "$SELF" | sed 's/^# \{0,1\}//' ;;
*)
	echo "Unknown command: $1 (try: help)"
	exit 64
	;;
esac
