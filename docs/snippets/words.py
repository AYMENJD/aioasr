import asyncio

import aioasr as asr


async def main():
    async with asr.open(language="en") as speech:
        talk = await speech.recognize("talk.wav")

    print(talk.text)
    for word in talk.words:
        print(f"{word.start:.2f}", word.text)


asyncio.run(main())
