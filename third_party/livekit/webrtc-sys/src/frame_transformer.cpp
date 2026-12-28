// Cloche patch: see include/livekit/frame_transformer.h.
//
// Licensed under the Apache License, Version 2.0.

#include "livekit/frame_transformer.h"

#include <span>
#include <string>

#include "api/make_ref_counted.h"

namespace livekit_ffi {

FrameTransformAdapter::FrameTransformAdapter(
    rust::Box<FrameTransformHandler> handler)
    : handler_(std::move(handler)) {}

void FrameTransformAdapter::Transform(
    std::unique_ptr<webrtc::TransformableFrameInterface> frame) {
  webrtc::scoped_refptr<webrtc::TransformedFrameCallback> callback;
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (!handler_) {
      return;
    }
    auto sink = sink_callbacks_.find(frame->GetSsrc());
    callback = sink != sink_callbacks_.end() ? sink->second : callback_;
    if (!callback) {
      return;
    }

    // The mime type says which interface the frame has, without RTTI (not
    // every prebuilt enables it). Anything but audio/ or video/ is dropped.
    const std::string mime = frame->GetMimeType();
    FrameInfo info;
    info.ssrc = frame->GetSsrc();
    info.payload_type = frame->GetPayloadType();
    info.key_frame = false;
    if (mime.rfind("video/", 0) == 0) {
      info.kind = FrameKind::Video;
      info.key_frame =
          static_cast<webrtc::TransformableVideoFrameInterface*>(frame.get())
              ->IsKeyFrame();
    } else if (mime.rfind("audio/", 0) == 0) {
      info.kind = FrameKind::Audio;
    } else {
      return;
    }
    const std::span<const uint8_t> data = frame->GetData();

    rust::Vec<uint8_t> out;
    if (!transform_frame(**handler_, info, rust::Str(mime.data(), mime.size()),
                         rust::Slice<const uint8_t>(data.data(), data.size()),
                         out)) {
      return;
    }
    frame->SetData(std::span<const uint8_t>(out.data(), out.size()));
  }
  callback->OnTransformedFrame(std::move(frame));
}

void FrameTransformAdapter::RegisterTransformedFrameCallback(
    webrtc::scoped_refptr<webrtc::TransformedFrameCallback> callback) {
  std::lock_guard<std::mutex> lock(mutex_);
  callback_ = std::move(callback);
}

void FrameTransformAdapter::RegisterTransformedFrameSinkCallback(
    webrtc::scoped_refptr<webrtc::TransformedFrameCallback> callback,
    uint32_t ssrc) {
  std::lock_guard<std::mutex> lock(mutex_);
  sink_callbacks_[ssrc] = std::move(callback);
}

void FrameTransformAdapter::UnregisterTransformedFrameCallback() {
  std::lock_guard<std::mutex> lock(mutex_);
  callback_ = nullptr;
}

void FrameTransformAdapter::UnregisterTransformedFrameSinkCallback(
    uint32_t ssrc) {
  std::lock_guard<std::mutex> lock(mutex_);
  sink_callbacks_.erase(ssrc);
}

void FrameTransformAdapter::Detach() {
  std::lock_guard<std::mutex> lock(mutex_);
  handler_.reset();
}

FrameTransform::FrameTransform(
    webrtc::scoped_refptr<FrameTransformAdapter> adapter)
    : adapter_(std::move(adapter)) {}

FrameTransform::~FrameTransform() {
  adapter_->Detach();
}

std::shared_ptr<FrameTransform> new_frame_transform_for_rtp_sender(
    std::shared_ptr<RtpSender> sender,
    rust::Box<FrameTransformHandler> handler) {
  auto adapter = webrtc::make_ref_counted<FrameTransformAdapter>(
      std::move(handler));
  sender->rtc_sender()->SetFrameTransformer(adapter);
  return std::make_shared<FrameTransform>(adapter);
}

std::shared_ptr<FrameTransform> new_frame_transform_for_rtp_receiver(
    std::shared_ptr<RtpReceiver> receiver,
    rust::Box<FrameTransformHandler> handler) {
  auto adapter = webrtc::make_ref_counted<FrameTransformAdapter>(
      std::move(handler));
  receiver->rtc_receiver()->SetFrameTransformer(adapter);
  return std::make_shared<FrameTransform>(adapter);
}

}  // namespace livekit_ffi
