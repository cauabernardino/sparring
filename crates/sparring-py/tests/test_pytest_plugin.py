import subprocess
import sys

import pytest

PING = """
protocol: raw
messages:
  ping: "PING\\n"
  pong: "PONG\\n"
actions:
  - recv: ping
  - send: pong
"""

# The client of the inner tests: sends a request and reads the reply.
CLIENT = """
import socket

def exchange(address, request=b"PING\\n", reply_len=5):
    with socket.create_connection(address) as client:
        client.sendall(request)
        data = b""
        while len(data) < reply_len:
            chunk = client.recv(reply_len - len(data))
            if not chunk:
                break
            data += chunk
        return data
"""


@pytest.fixture
def project(pytester: pytest.Pytester) -> pytest.Pytester:
    pytester.makefile(".yaml", ping=PING)
    pytester.makepyfile(client=CLIENT)
    return pytester


def test_a_passed_run_passes_the_test(project: pytest.Pytester) -> None:
    project.makepyfile(
        """
        from client import exchange

        def test_ping(sparring_run):
            run = sparring_run("ping.yaml", timeout="10s")
            assert exchange(run.address("ping")) == b"PONG\\n"
        """
    )
    project.runpytest().assert_outcomes(passed=1)


def test_a_failed_run_fails_the_test_without_a_traceback(project: pytest.Pytester) -> None:
    project.makepyfile(
        """
        from client import exchange

        def test_ping(sparring_run):
            run = sparring_run("ping.yaml", timeout="10s")
            exchange(run.address("ping"), b"PANG\\n")
        """
    )
    result = project.runpytest()
    result.assert_outcomes(failed=1)  # not an error
    result.stdout.fnmatch_lines(["*#1 recv 'ping'*"])
    result.stdout.no_fnmatch_line("*def test_ping*")


def test_an_exception_in_the_test_stops_the_run_and_shows_its_report(project: pytest.Pytester) -> None:
    project.makepyfile(
        """
        def test_ping(sparring_run):
            sparring_run("ping.yaml", timeout="60s")
            raise ValueError("the client broke")
        """
    )
    result = project.runpytest()
    result.assert_outcomes(failed=1)
    result.stdout.fnmatch_lines(["*ValueError: the client broke*", "*Captured sparring call*", "*run was stopped*"])
    assert result.duration < 30


def test_a_relative_path_starts_at_the_test_file(project: pytest.Pytester, monkeypatch: pytest.MonkeyPatch) -> None:
    test_file = project.makepyfile(
        """
        from client import exchange

        def test_ping(sparring_run):
            run = sparring_run("ping.yaml", timeout="10s")
            assert exchange(run.address("ping")) == b"PONG\\n"
        """
    )
    monkeypatch.chdir(project.mkdir("elsewhere"))
    project.runpytest(str(test_file), "--rootdir", str(project.path)).assert_outcomes(passed=1)


def test_a_prepared_run_gives_a_fixed_port(project: pytest.Pytester) -> None:
    project.makepyfile(
        """
        import socket
        import sparring
        from client import exchange

        def test_ping(sparring_run):
            # A different process can take the port after the probe closes. The risk is small.
            with socket.socket() as probe:
                probe.bind(("127.0.0.1", 0))
                port = probe.getsockname()[1]
            prepared = sparring.Run(timeout="10s")
            prepared.scenario("ping.yaml", port=port)
            run = sparring_run(prepared)
            assert run is prepared
            assert run.address("ping") == ("127.0.0.1", port)
            exchange(run.address("ping"))
        """
    )
    project.runpytest().assert_outcomes(passed=1)


def test_a_run_with_an_option_or_another_source_is_a_type_error(project: pytest.Pytester) -> None:
    project.makepyfile(
        """
        import pytest
        import sparring

        def test_arguments(sparring_run):
            with pytest.raises(TypeError, match="only argument"):
                sparring_run(sparring.Run(), timeout="10s")
            with pytest.raises(TypeError, match="only argument"):
                sparring_run(sparring.Run(), "ping.yaml")
            with pytest.raises(TypeError, match="only argument"):
                sparring_run("ping.yaml", sparring.Run())
            with pytest.raises(TypeError, match="needs a scenario"):
                sparring_run()
        """
    )
    project.runpytest().assert_outcomes(passed=1)


def test_two_runs_in_one_test_name_their_scenarios(project: pytest.Pytester) -> None:
    project.makefile(".yaml", pong=PING)
    project.makepyfile(
        """
        from client import exchange

        def test_ping(sparring_run):
            first = sparring_run("ping.yaml", timeout="10s")
            second = sparring_run("pong.yaml", timeout="10s")
            exchange(first.address("ping"))
            exchange(second.address("pong"), b"PANG\\n")
        """
    )
    result = project.runpytest()
    result.assert_outcomes(failed=1)
    result.stdout.fnmatch_lines(["*sparring run 2 (pong):*"])
    result.stdout.no_fnmatch_line("*sparring run 1 (ping):*")


def test_several_scenarios_go_into_one_run(project: pytest.Pytester) -> None:
    project.makefile(".yaml", pong=PING)
    project.makepyfile(
        """
        from client import exchange

        def test_ping(sparring_run):
            run = sparring_run("ping.yaml", "pong.yaml", timeout="10s")
            exchange(run.address("ping"))
            exchange(run.address("pong"))
        """
    )
    project.runpytest().assert_outcomes(passed=1)


def test_an_async_client_works(project: pytest.Pytester) -> None:
    project.makepyfile(
        """
        import asyncio

        def test_ping(sparring_run):
            run = sparring_run("ping.yaml", timeout="10s")

            async def client():
                reader, writer = await asyncio.open_connection(*run.address("ping"))
                writer.write(b"PING\\n")
                reply = await reader.readexactly(5)
                writer.close()
                await writer.wait_closed()
                return reply

            assert asyncio.run(client()) == b"PONG\\n"
        """
    )
    project.runpytest().assert_outcomes(passed=1)


def test_an_invalid_scenario_raises_in_the_test(project: pytest.Pytester) -> None:
    project.makefile(".yaml", bad="protocol: raw\nactions:\n  - recv: missing\n")
    project.makepyfile(
        """
        import pytest
        import sparring

        def test_bad(sparring_run):
            with pytest.raises(sparring.ScenarioError):
                sparring_run("bad.yaml")
        """
    )
    project.runpytest().assert_outcomes(passed=1)


def test_a_client_that_a_fixture_closes_too_late_fails_at_the_run_timeout(project: pytest.Pytester) -> None:
    project.makefile(
        ".yaml",
        hangup='protocol: raw\nmessages:\n  ping: "PING\\n"\nactions:\n  - recv: ping\n  - expect_close\n',
    )
    project.makepyfile(
        """
        import socket
        import pytest

        @pytest.fixture
        def client(sparring_run):
            run = sparring_run("hangup.yaml", timeout="1s")
            with socket.create_connection(run.address("hangup")) as client:
                yield client  # closed in the teardown, after the wait for the run

        def test_ping(client):
            client.sendall(b"PING\\n")
        """
    )
    result = project.runpytest()
    result.assert_outcomes(failed=1)
    result.stdout.fnmatch_lines(["*run timed out*", "*#2 expect_close*"])


def test_a_failed_run_that_the_test_ended_itself_fails_the_test(project: pytest.Pytester) -> None:
    project.makepyfile(
        """
        from client import exchange

        def test_ping(sparring_run):
            run = sparring_run("ping.yaml", timeout="10s")
            exchange(run.address("ping"), b"PANG\\n")
            run.__exit__(None, None, None)
        """
    )
    result = project.runpytest()
    result.assert_outcomes(failed=1)
    result.stdout.fnmatch_lines(["*#1 recv 'ping'*"])


def test_a_skip_after_the_start_stops_the_run(project: pytest.Pytester) -> None:
    project.makepyfile(
        """
        import pytest

        def test_ping(sparring_run):
            sparring_run("ping.yaml", timeout="60s")
            pytest.skip("not today")
        """
    )
    result = project.runpytest()
    result.assert_outcomes(skipped=1)
    assert result.duration < 30


def test_the_teardown_stops_a_run_when_the_test_body_never_runs(project: pytest.Pytester) -> None:
    project.makepyfile(
        """
        import pytest

        @pytest.fixture
        def venue(sparring_run):
            return sparring_run("ping.yaml", timeout="60s")

        @pytest.fixture
        def broken(venue):
            raise RuntimeError("setup broke")

        def test_ping(broken):
            pass
        """
    )
    result = project.runpytest()
    result.assert_outcomes(errors=1)
    assert result.duration < 30


def test_pytest_loads_the_plugin_from_its_entry_point(project: pytest.Pytester) -> None:
    result = project.runpytest("--trace-config")
    result.stdout.fnmatch_lines(["*sparring.pytest_plugin*"])


def test_import_sparring_does_not_import_pytest() -> None:
    code = "import sparring, sys; sys.exit('pytest' in sys.modules)"
    assert subprocess.run([sys.executable, "-c", code], check=False).returncode == 0
