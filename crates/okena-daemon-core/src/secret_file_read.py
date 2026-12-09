# Print one field of a 1Password item on stdout. okena's daemon embeds this
# file and runs it when the `op` CLI is not installed
# (docs/reference/worktrees.md, "Secret files").
#
#   python secret_file_read.py <vault> <item> <field>
#
# The service-account token is read from OP_SERVICE_ACCOUNT_TOKEN, so it never
# shows in a process list. Needs the `onepassword-sdk` package.
import asyncio
import os
import sys


async def read(reference):
    from onepassword.client import Client

    client = await Client.authenticate(
        auth=os.environ["OP_SERVICE_ACCOUNT_TOKEN"],
        integration_name="okena",
        integration_version=os.environ.get("OKENA_VERSION") or "0.0.0",
    )
    return await client.secrets.resolve(reference)


def main():
    if len(sys.argv) != 4:
        sys.stderr.write("usage: secret_file_read.py <vault> <item> <field>\n")
        return 2
    if not os.environ.get("OP_SERVICE_ACCOUNT_TOKEN"):
        sys.stderr.write("OP_SERVICE_ACCOUNT_TOKEN is not set\n")
        return 2
    reference = "op://{}/{}/{}".format(*sys.argv[1:4])
    try:
        value = asyncio.run(read(reference))
    except Exception as error:
        # One line in the SDK's words. The value is never part of it.
        sys.stderr.write((" ".join(str(error).split()) or type(error).__name__) + "\n")
        return 1
    sys.stdout.write(value)
    sys.stdout.flush()
    return 0


sys.exit(main())
