"""The model for the tests with real speech."""

import asyncio
import os

import pytest

import aioasr as asr

MODEL_ID = "en-es-it-pt"


@pytest.fixture(scope="session")
def model() -> asr.ModelFiles:
    model_path = os.environ.get("AIOASR_TEST_ASR")
    vad_path = os.environ.get("AIOASR_TEST_VAD")
    if model_path and vad_path:
        return asr.ModelFiles(model_path, vad_path)
    if os.environ.get("AIOASR_TEST_DOWNLOAD") == "1":
        cache = asr.ModelCache()
        return asyncio.run(asyncio.wait_for(cache.download(MODEL_ID), 300))
    pytest.skip("set AIOASR_TEST_ASR and AIOASR_TEST_VAD or AIOASR_TEST_DOWNLOAD=1")
