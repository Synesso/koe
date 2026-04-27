set shell := ["bash", "-euo", "pipefail", "-c"]

dev:
	source ./bin/activate-hermit && cargo run
