import aioasr as asr


async def captions(microphone, screen):
    pcm = asr.PCMFormat(16_000)
    async with asr.open(language="en") as speech:
        async with speech.stream(microphone, format=pcm) as events:
            async for event in events:
                if event.kind == "partial":
                    screen.preview(event.text)
                elif event.kind == "final":
                    screen.write(event.text)
