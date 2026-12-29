"""Worker side of the daemon protocol: register methods and serve a host over stdio."""

from ._worker import RequestError, Worker

__version__ = "0.1.0"

__all__ = ["RequestError", "Worker", "__version__"]
