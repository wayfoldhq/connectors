# Troubleshooting Cursor

**403 when removing someone**: removing members through the API needs Cursor Enterprise. Remove them in the Cursor dashboard and mark the task done.

**401**: the key was deleted, or it doesn't have admin access. Create a new key and reconnect.

**429**: Cursor allows about 20 requests a minute per team. Wayfold waits and retries.
