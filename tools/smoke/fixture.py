"""A synthetic peer for tests of the validation machinery only."""

import json
import sys


def serve():
    for line in sys.stdin:
        request = json.loads(line)
        if "id" not in request:
            continue
        method = request["method"]
        if method == "initialize":
            result = {
                "protocolVersion": request["params"]["protocolVersion"],
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "probe", "version": "0"},
            }
        elif method == "tools/list":
            result = {"tools": [{"name": "ping", "inputSchema": {"type": "object"}}]}
        elif method == "tools/call":
            valid = request["params"]["name"] == "ping"
            result = {
                "isError": not valid,
                "content": [{"type": "text", "text": "pong" if valid else "unknown"}],
            }
        else:
            raise ValueError("unexpected method")
        print(
            json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}),
            flush=True,
        )


if __name__ == "__main__":
    match sys.argv[1]:
        case "tty":
            print("interactive" if sys.stdin.isatty() else "batch")
        case "counter":
            value = 0
            for action in sys.stdin.read():
                if action == "+":
                    value += 1
                elif action == "-" and value:
                    value -= 1
                elif action == "0":
                    value = 0
                print(value)
        case "mcp":
            serve()
        case _:
            sys.exit(2)
