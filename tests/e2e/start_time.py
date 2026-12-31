"""How long a VM takes to start."""

import os
import statistics
import sys
import time

from harness.cases import DevShellTest, manual
from harness.hotdesk import TIMEOUT, environment, run, start
from harness.places import PROJECT


@manual(
    "a change of what happens at the start or the end, such as a new kernel or image"
)
class StartTime(DevShellTest):
    def test_start_time(self):
        self.measure(PROJECT, environment())

    def test_start_time_with_a_dev_shell(self):
        self.measure(self.project, self.environment())

    def test_start_time_with_a_package(self):
        config = self.root / "config.toml"
        package = os.environ["HOTDESK_E2E_PACKAGE"]
        config.write_text(f'[profiles.claude]\npackage = "{package}"\n')
        self.measure(PROJECT, environment(HOTDESK_CONFIG=config))

    def test_start_time_with_docker(self):
        env = environment()
        self.measure(PROJECT, env, options=("--docker",))
        self.measure(
            PROJECT, env, "docker info > /dev/null; echo", options=("--docker",)
        )

    def test_start_time_with_caches(self):
        config = self.root / "hotdesk.toml"
        one = '[caches]\na = "~/.a"\nb = "target"\n'
        three = '[caches]\na = "~/.a"\n' + "".join(
            f'{name} = {{ path = "{path}", key = "{key}" }}\n'
            for name, path, key in (("b", "target", ":global"), ("c", "~/.c", "start"))
        )
        env = environment(HOTDESK_PROJECT_CONFIG=config)
        for text, script in (
            (one, "date > target/file"),
            (three, "date | tee target/file ~/.a/file > ~/.c/file"),
        ):
            config.write_text(text)
            self.measure(PROJECT, env)
            # The end takes longer if there is something to save.
            self.measure(PROJECT, env, f"echo; {script}")

    def measure(self, project, env, script="echo", options=()):
        first, total = [], []
        run("shell", "-c", "true", cwd=project, env=env)
        for _ in range(20):
            begin = time.monotonic()
            process = start(*options, "shell", "-c", script, cwd=project, env=env)
            process.stdout.readline()
            first.append((time.monotonic() - begin) * 1000)
            process.communicate(timeout=TIMEOUT)
            total.append((time.monotonic() - begin) * 1000)
        for name, times in (
            ("until a command runs", first),
            ("until hotdesk has ended", total),
        ):
            print(
                f"\n  {name}: median {statistics.median(times):.0f} ms,"
                f" {min(times):.0f} to {max(times):.0f} ms",
                end="",
                file=sys.stderr,
            )
        print(file=sys.stderr)
