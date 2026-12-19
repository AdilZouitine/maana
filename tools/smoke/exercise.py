"""Isolated subprocess contracts. All fixtures and requests are synthetic."""

import asyncio
import os
import pty
import subprocess
import sys
import unittest


def child(mode):
    return [sys.executable, "-I", "fixture.py", mode]


class Session(unittest.TestCase):
    def test_terminal(self):
        master, slave = pty.openpty()
        try:
            attached = subprocess.check_output(child("tty"), stdin=slave, timeout=5)
            self.assertEqual(attached, b"interactive\n")
        finally:
            os.close(slave)
            os.close(master)
        detached = subprocess.check_output(child("tty"), input=b"", timeout=5)
        self.assertEqual(detached, b"batch\n")

    def test_mcp(self):
        from mcp import ClientSession, StdioServerParameters
        from mcp.client.stdio import stdio_client

        async def handshake():
            command, *args = child("mcp")
            params = StdioServerParameters(command=command, args=args)
            async with stdio_client(params) as streams:
                async with ClientSession(*streams) as client:
                    await client.initialize()
                    tools = await client.list_tools()
                    self.assertEqual([tool.name for tool in tools.tools], ["ping"])
                    response = await client.call_tool("ping", {})
                    self.assertFalse(response.isError)
                    self.assertEqual(response.content[0].text, "pong")
                    refused = await client.call_tool("unknown", {})
                    self.assertTrue(refused.isError)

        asyncio.run(asyncio.wait_for(handshake(), 15))

    def test_hypothesis(self):
        from hypothesis import settings
        from hypothesis.stateful import (
            RuleBasedStateMachine,
            rule,
            run_state_machine_as_test,
        )

        class Counter(RuleBasedStateMachine):
            def __init__(self):
                super().__init__()
                self.actions = []

            @rule()
            def increment(self):
                self.actions.append("+")

            @rule()
            def decrement(self):
                self.actions.append("-")

            def teardown(self):
                script = "".join(self.actions) + "0-"
                output = subprocess.check_output(
                    child("counter"), input=script, text=True, timeout=5
                )
                values = list(map(int, output.splitlines()))
                self_case.assertEqual(len(values), len(script))
                self_case.assertGreaterEqual(min(values), 0)
                self_case.assertEqual(values[-2:], [0, 0])
                for before, action, after in zip([0] + values, script, values):
                    if action == "+":
                        self_case.assertEqual(after - before, 1)
                    if action == "-" and before:
                        self_case.assertEqual(before - after, 1)

        self_case = self
        config = settings(max_examples=20, stateful_step_count=20, deadline=None)
        run_state_machine_as_test(Counter, settings=config)


if __name__ == "__main__":
    unittest.main()
