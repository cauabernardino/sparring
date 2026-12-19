CARGO ?= cargo
UV    ?= uv
PY    := crates/sparring-py

.DEFAULT_GOAL := help
.PHONY: help build release test fmt fmt-check clippy lint py py-types wheel package check clean

help: ## List targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F ':.*## ' '{printf "  %-10s %s\n", $$1, $$2}'

build: ## Debug build of every crate
	$(CARGO) build --workspace

release: ## Optimised CLI binary (target/release/sparring)
	$(CARGO) build --release -p sparring

test: ## Rust tests
	$(CARGO) test --workspace

fmt: ## Format Rust code
	$(CARGO) fmt --all

fmt-check:
	$(CARGO) fmt --all --check

clippy:
	$(CARGO) clippy --workspace --all-targets -- -D warnings

lint: fmt-check clippy ## rustfmt check + clippy, warnings as errors

py: ## Build the Python extension and run its tests (e.g. PYTHON=3.15 PYTEST=8.0.0)
	cd $(PY) && $(UV) run $(if $(PYTHON),--python $(PYTHON)) $(if $(PYTEST),--with pytest==$(PYTEST)) pytest -q tests

py-types: ## Type-check the Python package with ty
	cd $(PY) && $(UV) run ty check

wheel: ## Python sdist + wheel into target/wheels
	cd $(PY) && $(UV) build -o ../../target/wheels

package: ## Dry-run crates.io packaging of the published crates
	$(CARGO) package --workspace --exclude sparring-py --allow-dirty

check: lint test py-types py ## Everything CI runs

clean: ## Remove build output and the Python venv
	$(CARGO) clean
	rm -rf $(PY)/.venv
