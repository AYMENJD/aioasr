import asyncio

import aioasr as asr
from pytdbot import Client, types

client = Client(
    token="TOKEN",  # Your bot token from @BotFather
    api_id=0,  # From https://my.telegram.org/apps
    api_hash="API_HASH",
    files_directory="BotDB",  # Path where to store TDLib files
    database_encryption_key="1234voicebot$",
)


async def decode(path: str) -> asr.PCM:
    # Voice messages are OGG files, ffmpeg turns them into plain samples
    ffmpeg = await asyncio.create_subprocess_exec(
        *("ffmpeg", "-nostdin", "-v", "error", "-i", path),
        *("-ac", "1", "-ar", "16000", "-f", "s16le", "-"),
        stdout=asyncio.subprocess.PIPE,
    )
    samples, _ = await ffmpeg.communicate()
    return asr.PCM(samples, format=asr.PCMFormat(16_000))


async def main():
    # The model is loaded once and shared by all chats
    async with asr.open(language="en", workers=2) as speech:

        @client.on_message()
        async def write_down(c: Client, message: types.Message):
            if not isinstance(message.content, types.MessageVoiceNote):
                return

            async with message.action("typing"):
                file = await message.download()
                if not file:  # An error from Telegram
                    return
                text = await speech.text(await decode(file.path))

            await message.reply_text(text[:4096] or "I can't hear anyone in there 🤔")

        await client.run()


asyncio.run(main())
