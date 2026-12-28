import asyncio

import aioasr as asr


async def main():
    talk = await asr.recognize("talk.wav", language="en")

    print(talk.text)
    for word in talk.words:
        print(f"{word.start:.2f}", word.text)


asyncio.run(main())
