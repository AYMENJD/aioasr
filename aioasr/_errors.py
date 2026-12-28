"""Exceptions raised by aioasr."""


class ASRError(Exception):
    """Base class of all errors of this library."""


class AudioError(ASRError):
    """The audio cannot be read, or does not match its format."""


class ModelError(ASRError):
    """A model cannot be downloaded, checked or loaded."""


class ModelNotCachedError(ModelError):
    """A model is not on the disk and downloads are turned off."""


class LanguageError(ASRError):
    """There is no model for this language, or the opened model does not know it."""


class LanguageDetectionError(LanguageError):
    """There is speech, but it is not clear in which language."""


class ClosedError(ASRError):
    """The recognizer was closed."""


class SessionClosedError(ClosedError):
    """The live session was finished or closed."""
