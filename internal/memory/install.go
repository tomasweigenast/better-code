package memory

import (
	"archive/tar"
	"compress/gzip"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"hash"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"time"
)

// EngramVersion is the engram release bc runs. The checksums below are the
// SHA-256 of each release asset, verified before anything is extracted.
const EngramVersion = "3.8.0"

// engramSHA256 maps <goos>_<goarch> to the release asset's SHA-256.
var engramSHA256 = map[string]string{
	"darwin_arm64": "2de91724207d8db7dbcc7aee17def5d601e13e47b08472f4cd4973047643dc15",
	"darwin_amd64": "071f251b347b9ae16f41f01be37571ebaa8d1edc8909a66114af79dbfc925d56",
	"linux_amd64":  "e2150199005ebb5b8177eae293497f5e9e798891b31e1a10d1ac5c68e0a57738",
	"linux_arm64":  "adb1ddc2d89e02d15df55618f40f44cc1d919614ce9b06f0db2194afbff6230a",
}

// releaseBase is where the assets come from (a variable so tests can serve
// their own archive).
var releaseBase = "https://github.com/Gentleman-Programming/engram/releases/download/v" + EngramVersion + "/"

// maxBinary bounds the extracted engram binary.
const maxBinary = 200 << 20

// Asset is the release asset name for this platform.
func Asset(goos, goarch string) string {
	return fmt.Sprintf("engram_%s_%s_%s.tar.gz", EngramVersion, goos, goarch)
}

// Install downloads the pinned engram for this platform into the engram
// directory under home, verifies its checksum and installs the binary
// atomically. Nothing is downloaded unless the caller asks for it.
func Install(ctx context.Context, home string) (string, error) {
	key := runtime.GOOS + "_" + runtime.GOARCH
	sum, ok := engramSHA256[key]
	if !ok {
		return "", fmt.Errorf("memory: no engram %s build for %s", EngramVersion, key)
	}
	return installFrom(ctx, releaseBase+Asset(runtime.GOOS, runtime.GOARCH), sum, BinPath(home))
}

// BinPath is where the installed engram binary lives under home.
func BinPath(home string) string { return filepath.Join(Dir(home), "bin", "engram") }

// Dir is the engram directory under home (0700): binary, data and socket.
func Dir(home string) string { return filepath.Join(home, "engram") }

// installFrom fetches url, checks it is the archive with the SHA-256 sum and
// installs its "engram" entry at dest.
func installFrom(ctx context.Context, url, sum, dest string) (string, error) {
	dir := filepath.Dir(dest)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return "", err
	}
	tmp, err := os.CreateTemp(dir, "download-*.tar.gz")
	if err != nil {
		return "", err
	}
	defer os.Remove(tmp.Name())
	defer tmp.Close()

	h := sha256.New()
	if err := download(ctx, url, tmp, h); err != nil {
		return "", err
	}
	if got := hex.EncodeToString(h.Sum(nil)); got != sum {
		return "", fmt.Errorf("memory: engram checksum mismatch: got %s, want %s", got, sum)
	}
	if _, err := tmp.Seek(0, io.SeekStart); err != nil {
		return "", err
	}
	if err := extractEngram(tmp, dest); err != nil {
		return "", err
	}
	return dest, nil
}

// downloadTries is how many times a download is attempted, and downloadWait
// the pause before the next try (a variable so tests don't wait).
const downloadTries = 6

var downloadWait = func(try int) time.Duration { return min(time.Duration(try)*2*time.Second, 8*time.Second) }

// downloadClient gives up early on a connection that does not come up, so a
// flaky network costs a retry on a new connection and not minutes.
var downloadClient = &http.Client{
	Timeout: 5 * time.Minute,
	Transport: &http.Transport{
		Proxy:                 http.ProxyFromEnvironment,
		DialContext:           (&net.Dialer{Timeout: 8 * time.Second}).DialContext,
		TLSHandshakeTimeout:   10 * time.Second,
		ResponseHeaderTimeout: 20 * time.Second,
		ForceAttemptHTTP2:     true,
		DisableKeepAlives:     true,
	},
}

// download writes url to f and h, retrying network errors and 5xx/429
// answers. Each try starts over: the caller checks the checksum.
func download(ctx context.Context, url string, f *os.File, h hash.Hash) error {
	var err error
	for try := 1; ; try++ {
		var retry bool
		if retry, err = downloadOnce(ctx, url, f, h); err == nil {
			return nil
		}
		if !retry || ctx.Err() != nil {
			return fmt.Errorf("memory: download engram: %w", err)
		}
		if try == downloadTries {
			return fmt.Errorf("memory: download engram: no connection to GitHub after %d tries, try again in a moment: %w", try, err)
		}
		select {
		case <-ctx.Done():
			return fmt.Errorf("memory: download engram: %w", ctx.Err())
		case <-time.After(downloadWait(try)):
		}
	}
}

func downloadOnce(ctx context.Context, url string, f *os.File, h hash.Hash) (retry bool, err error) {
	if _, err := f.Seek(0, io.SeekStart); err != nil {
		return false, err
	}
	if err := f.Truncate(0); err != nil {
		return false, err
	}
	h.Reset()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, url, nil)
	if err != nil {
		return false, err
	}
	resp, err := downloadClient.Do(req)
	if err != nil {
		return true, err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return resp.StatusCode >= 500 || resp.StatusCode == http.StatusTooManyRequests, fmt.Errorf("HTTP %d", resp.StatusCode)
	}
	_, err = io.Copy(io.MultiWriter(f, h), resp.Body)
	return true, err
}

// extractEngram reads the verified archive and writes only its "engram"
// entry to dest, through a temporary file renamed into place.
func extractEngram(archive io.Reader, dest string) error {
	gz, err := gzip.NewReader(archive)
	if err != nil {
		return fmt.Errorf("memory: engram archive: %w", err)
	}
	defer gz.Close()
	tr := tar.NewReader(gz)
	for {
		hdr, err := tr.Next()
		if errors.Is(err, io.EOF) {
			return errors.New("memory: engram archive has no engram binary")
		}
		if err != nil {
			return fmt.Errorf("memory: engram archive: %w", err)
		}
		if hdr.Typeflag != tar.TypeReg || filepath.Base(hdr.Name) != "engram" || strings.Contains(hdr.Name, "..") {
			continue
		}
		if hdr.Size > maxBinary {
			return fmt.Errorf("memory: engram binary too large (%d bytes)", hdr.Size)
		}
		tmp, err := os.CreateTemp(filepath.Dir(dest), "engram-*.tmp")
		if err != nil {
			return err
		}
		defer os.Remove(tmp.Name())
		if _, err := io.Copy(tmp, io.LimitReader(tr, maxBinary)); err != nil {
			tmp.Close()
			return err
		}
		if err := tmp.Chmod(0o755); err != nil {
			tmp.Close()
			return err
		}
		if err := tmp.Sync(); err != nil {
			tmp.Close()
			return err
		}
		if err := tmp.Close(); err != nil {
			return err
		}
		return os.Rename(tmp.Name(), dest)
	}
}
