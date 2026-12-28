// Cloche patch: a generic encoded-frame transform (insertable streams) whose
// per-frame work runs in Rust. Not part of upstream LiveKit.
//
// Licensed under the Apache License, Version 2.0.

#pragma once

#include <map>
#include <memory>
#include <mutex>
#include <optional>

#include "api/frame_transformer_interface.h"
#include "api/scoped_refptr.h"
#include "livekit/rtp_receiver.h"
#include "livekit/rtp_sender.h"
#include "rust/cxx.h"

namespace livekit_ffi {
class FrameTransform;
struct FrameTransformHandler;
}  // namespace livekit_ffi
#include "webrtc-sys/src/frame_transformer.rs.h"

namespace livekit_ffi {

// The transformer libwebrtc calls on its encoder and depacketizer threads.
// Each frame goes through the Rust handler; a frame it refuses, or any frame
// after Detach, is dropped and never reaches the packetizer or decoder.
class FrameTransformAdapter : public webrtc::FrameTransformerInterface {
 public:
  explicit FrameTransformAdapter(rust::Box<FrameTransformHandler> handler);

  void Transform(
      std::unique_ptr<webrtc::TransformableFrameInterface> frame) override;
  void RegisterTransformedFrameCallback(
      webrtc::scoped_refptr<webrtc::TransformedFrameCallback> callback)
      override;
  void RegisterTransformedFrameSinkCallback(
      webrtc::scoped_refptr<webrtc::TransformedFrameCallback> callback,
      uint32_t ssrc) override;
  void UnregisterTransformedFrameCallback() override;
  void UnregisterTransformedFrameSinkCallback(uint32_t ssrc) override;

  // Releases the handler. Waits for a frame in progress, so no handler call
  // runs once this returns.
  void Detach();

 private:
  std::mutex mutex_;
  std::optional<rust::Box<FrameTransformHandler>> handler_;
  webrtc::scoped_refptr<webrtc::TransformedFrameCallback> callback_;
  std::map<uint32_t, webrtc::scoped_refptr<webrtc::TransformedFrameCallback>>
      sink_callbacks_;
};

// Rust's handle on one attached transform. Dropping it detaches the handler:
// the sender or receiver then drops every frame until it is given another.
class FrameTransform {
 public:
  explicit FrameTransform(webrtc::scoped_refptr<FrameTransformAdapter> adapter);
  ~FrameTransform();

 private:
  webrtc::scoped_refptr<FrameTransformAdapter> adapter_;
};

std::shared_ptr<FrameTransform> new_frame_transform_for_rtp_sender(
    std::shared_ptr<RtpSender> sender,
    rust::Box<FrameTransformHandler> handler);

std::shared_ptr<FrameTransform> new_frame_transform_for_rtp_receiver(
    std::shared_ptr<RtpReceiver> receiver,
    rust::Box<FrameTransformHandler> handler);

}  // namespace livekit_ffi
