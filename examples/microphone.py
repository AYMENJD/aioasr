import asyncio

import aioasr as asr
import sounddevice  # pip install sounddevice

FORMAT = asr.PCMFormat(16_000)


async def microphone():
    loop = asyncio.get_running_loop()
    chunks = asyncio.Queue()

    def heard(data, frames, time, status):
        loop.call_soon_threadsafe(chunks.put_nowait, bytes(data))

    with sounddevice.RawInputStream(
        samplerate=FORMAT.sample_rate,
        channels=1,
        dtype="int16",
        blocksize=1600,  # 100 ms
        callback=heard,
    ):
        # The model is ready and the microphone is on
        print("Listening, press Ctrl+C to stop")
        while True:
            yield await chunks.get()


async def main():
    async with asr.open(language="en") as speech:
        async for event in speech.stream(microphone(), format=FORMAT):
            if event.kind == "partial":  # May still change
                print("\r\033[K" + event.text, end="", flush=True)
            elif event.kind == "final":
                print("\r\033[K" + event.text)


try:
    asyncio.run(main())
except KeyboardInterrupt:  # Ctrl+C
    print()
