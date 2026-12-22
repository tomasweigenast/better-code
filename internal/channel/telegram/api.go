package telegram

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"time"
)

// api is a minimal Telegram Bot API client (long polling, no webhooks).
type api struct {
	base string // https://api.telegram.org/bot<token>
	http *http.Client
}

type update struct {
	ID      int `json:"update_id"`
	Message *struct {
		From *struct {
			ID int64 `json:"id"`
		} `json:"from"`
		Chat struct {
			ID int64 `json:"id"`
		} `json:"chat"`
		Text    string `json:"text"`
		ReplyTo *struct {
			Text string `json:"text"`
		} `json:"reply_to_message"`
	} `json:"message"`
	Callback *struct {
		ID   string `json:"id"`
		From struct {
			ID int64 `json:"id"`
		} `json:"from"`
		Data    string `json:"data"`
		Message *struct {
			ID   int `json:"message_id"`
			Chat struct {
				ID int64 `json:"id"`
			} `json:"chat"`
			Text string `json:"text"`
		} `json:"message"`
	} `json:"callback_query"`
}

type button struct {
	Text string `json:"text"`
	Data string `json:"callback_data"`
}

func (a *api) call(ctx context.Context, method string, params any, out any) error {
	body, _ := json.Marshal(params)
	req, err := http.NewRequestWithContext(ctx, "POST", a.base+"/"+method, bytes.NewReader(body))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := a.http.Do(req)
	if err != nil {
		// The URL holds the bot token: keep it out of errors, which are logged.
		var ue *url.Error
		if errors.As(err, &ue) {
			err = ue.Err
		}
		return err
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	var env struct {
		OK          bool            `json:"ok"`
		Description string          `json:"description"`
		Result      json.RawMessage `json:"result"`
	}
	if err := json.Unmarshal(raw, &env); err != nil {
		return fmt.Errorf("%s: bad response (%d)", method, resp.StatusCode)
	}
	if !env.OK {
		return fmt.Errorf("%s: %s", method, env.Description)
	}
	if out != nil {
		return json.Unmarshal(env.Result, out)
	}
	return nil
}

func (a *api) updates(ctx context.Context, offset int) ([]update, error) {
	var us []update
	err := a.call(ctx, "getUpdates", map[string]any{
		"offset": offset, "timeout": 30,
		"allowed_updates": []string{"message", "callback_query"},
	}, &us)
	return us, err
}

// sendText sends plain text (no parse mode: model output is arbitrary),
// split into chunks. Buttons are attached to the last chunk.
func (a *api) sendText(ctx context.Context, chat int64, text string, buttons [][]button) error {
	chunks := Chunk(text, MaxMessage)
	for i, c := range chunks {
		p := map[string]any{"chat_id": chat, "text": c}
		if i == len(chunks)-1 && len(buttons) > 0 {
			p["reply_markup"] = map[string]any{"inline_keyboard": buttons}
		}
		if err := a.call(ctx, "sendMessage", p, nil); err != nil {
			return err
		}
	}
	return nil
}

// forceReply asks the client to open a reply to this message; the reply's
// reply_to_message carries text back to the bot.
func (a *api) forceReply(ctx context.Context, chat int64, text string) error {
	return a.call(ctx, "sendMessage", map[string]any{
		"chat_id": chat, "text": text,
		"reply_markup": map[string]any{"force_reply": true},
	}, nil)
}

// done replaces a message's buttons with a one-line outcome.
func (a *api) done(ctx context.Context, chat int64, msg int, text, outcome string) {
	if text == "" {
		_ = a.call(ctx, "editMessageReplyMarkup", map[string]any{
			"chat_id": chat, "message_id": msg, "reply_markup": map[string]any{"inline_keyboard": [][]button{}},
		}, nil)
		return
	}
	_ = a.call(ctx, "editMessageText", map[string]any{
		"chat_id": chat, "message_id": msg, "text": text + "\n\n" + outcome,
	}, nil)
}

func (a *api) answer(ctx context.Context, id, text string) {
	_ = a.call(ctx, "answerCallbackQuery", map[string]any{"callback_query_id": id, "text": text}, nil)
}

var defaultHTTP = &http.Client{Timeout: 45 * time.Second}
