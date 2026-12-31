"""A line of limited speed, for tests: slow-line.py <own port> <port of the relay> <MB per second each way>"""
import asyncio, sys, time
own, relay, speed = int(sys.argv[1]), int(sys.argv[2]), float(sys.argv[3]) * 1e6
free = {"up": 0.0, "down": 0.0}  # when the line has sent what it got; shared by all connections

async def pump(reader, writer, way):
    try:
        while data := await reader.read(65536):
            free[way] = max(free[way], time.monotonic()) + len(data) / speed
            await asyncio.sleep(free[way] - time.monotonic())
            writer.write(data)
            await writer.drain()
    except OSError:
        pass
    writer.close()

async def serve(reader, writer):
    try:
        there = await asyncio.open_connection("127.0.0.1", relay)
    except OSError:
        return writer.close()
    await asyncio.gather(pump(reader, there[1], "up"), pump(there[0], writer, "down"))

async def main():
    async with await asyncio.start_server(serve, "127.0.0.1", own) as server:
        await server.serve_forever()

asyncio.run(main())
