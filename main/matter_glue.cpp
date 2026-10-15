/*
 * Matter side of the switch:
 *  - matter_*(): LevelControl / ColorControl commands to every bound light (via the binding table)
 *  - subscriptions to OnOff, CurrentLevel and color temperature on every bound light,
 *    forwarded to the Rust app
 *  - link status reporting for the display
 */

#include "matter_glue.h"

#include <esp_log.h>
#include <esp_matter.h>
#include <esp_matter_client.h>

#include <app/InteractionModelEngine.h>
#include <app/ReadClient.h>
#include <app/clusters/bindings/binding-table.h>
#include <app/data-model/EncodableToTLV.h>
#include <app/server/Server.h>

#include <switch_app.h>


using namespace chip;
using namespace chip::app;
using namespace chip::app::Clusters;
using namespace esp_matter;

static const char *TAG = "matter_glue";

namespace {

constexpr size_t kMaxLights = 4;
constexpr size_t kMaxEndpointsPerLight = 2;
constexpr size_t kPathsPerEndpoint = 5;
constexpr uint16_t kMaxIntervalCeilingS = 60;
constexpr System::Clock::Seconds32 kRefreshPeriod(15);

uint16_t g_switch_endpoint = 0;
int g_last_status = -1;

void notify_status();

/* ---------------------------------------------------------------------------
 * Subscriptions
 *
 * One subscription per bound node, covering OnOff and CurrentLevel on each bound
 * endpoint. KeepSubscriptions=false makes the light drop stale subscriptions
 * from earlier boots of this switch.
 * ------------------------------------------------------------------------- */

struct Target {
    FabricIndex fabric = kUndefinedFabricIndex;
    NodeId node = kUndefinedNodeId;
    EndpointId endpoints[kMaxEndpointsPerLight] = {};
    uint8_t endpoint_count = 0;

    bool SameNode(const Target &other) const { return fabric == other.fabric && node == other.node; }

    bool operator==(const Target &other) const
    {
        if (!SameNode(other) || endpoint_count != other.endpoint_count) {
            return false;
        }
        for (uint8_t i = 0; i < endpoint_count; i++) {
            if (endpoints[i] != other.endpoints[i]) {
                return false;
            }
        }
        return true;
    }

    void AddEndpoint(EndpointId ep)
    {
        for (uint8_t i = 0; i < endpoint_count; i++) {
            if (endpoints[i] == ep) {
                return;
            }
        }
        if (endpoint_count < kMaxEndpointsPerLight) {
            endpoints[endpoint_count++] = ep;
        } else {
            ESP_LOGW(TAG, "Too many bound endpoints on node 0x" ChipLogFormatX64, ChipLogValueX64(node));
        }
    }
};

class LightSubscription final : public ReadClient::Callback {
public:
    enum class State : uint8_t { kIdle, kConnecting, kSubscribing, kSubscribed, kResubscribing, kFailed };

    LightSubscription() : mOnConnected(OnConnected, this), mOnFailure(OnConnectionFailure, this) {}

    State GetState() const { return mState; }
    const Target &GetTarget() const { return mTarget; }

    void Start(const Target &target)
    {
        Stop();
        mTarget = target;
        Connect();
    }

    void RetryIfFailed()
    {
        if (mState == State::kFailed) {
            Connect();
        }
    }

    void Stop()
    {
        mOnConnected.Cancel();
        mOnFailure.Cancel();
        mClient.reset();
        mState = State::kIdle;
    }

private:
    void Connect()
    {
        ESP_LOGI(TAG, "Connecting to light 0x" ChipLogFormatX64, ChipLogValueX64(mTarget.node));
        mOnConnected.Cancel();
        mOnFailure.Cancel();
        mState = State::kConnecting;
        Server::GetInstance().GetCASESessionManager()->FindOrEstablishSession(ScopedNodeId(mTarget.node, mTarget.fabric),
                                                                             &mOnConnected, &mOnFailure);
    }

    static void OnConnected(void *context, Messaging::ExchangeManager &exchange_mgr, const SessionHandle &session)
    {
        static_cast<LightSubscription *>(context)->Subscribe(exchange_mgr, session);
    }

    static void OnConnectionFailure(void *context, const ScopedNodeId &peer, CHIP_ERROR error)
    {
        auto *self = static_cast<LightSubscription *>(context);
        ESP_LOGW(TAG, "CASE to 0x" ChipLogFormatX64 " failed: %" CHIP_ERROR_FORMAT, ChipLogValueX64(peer.GetNodeId()),
                 error.Format());
        self->mState = State::kFailed;
        notify_status();
    }

    void Subscribe(Messaging::ExchangeManager &exchange_mgr, const SessionHandle &session)
    {
        size_t path_count = 0;
        for (uint8_t i = 0; i < mTarget.endpoint_count; i++) {
            EndpointId ep = mTarget.endpoints[i];
            mPaths[path_count++] = AttributePathParams(ep, OnOff::Id, OnOff::Attributes::OnOff::Id);
            mPaths[path_count++] = AttributePathParams(ep, LevelControl::Id, LevelControl::Attributes::CurrentLevel::Id);
            // Lights without color temperature support answer these paths with an error status;
            // the subscription itself still succeeds.
            mPaths[path_count++] =
                AttributePathParams(ep, ColorControl::Id, ColorControl::Attributes::ColorTemperatureMireds::Id);
            mPaths[path_count++] =
                AttributePathParams(ep, ColorControl::Id, ColorControl::Attributes::ColorTempPhysicalMinMireds::Id);
            mPaths[path_count++] =
                AttributePathParams(ep, ColorControl::Id, ColorControl::Attributes::ColorTempPhysicalMaxMireds::Id);
        }

        ReadPrepareParams params(session);
        params.mpAttributePathParamsList = mPaths;
        params.mAttributePathParamsListSize = path_count;
        params.mMinIntervalFloorSeconds = 0;
        params.mMaxIntervalCeilingSeconds = kMaxIntervalCeilingS;
        params.mKeepSubscriptions = false;
        params.mIsFabricFiltered = false;

        mClient = Platform::MakeUnique<ReadClient>(InteractionModelEngine::GetInstance(), &exchange_mgr, *this,
                                                   ReadClient::InteractionType::Subscribe);
        if (!mClient) {
            ESP_LOGE(TAG, "Out of memory allocating ReadClient");
            mState = State::kFailed;
            notify_status();
            return;
        }

        mState = State::kSubscribing;
        CHIP_ERROR err = mClient->SendAutoResubscribeRequest(std::move(params));
        if (err != CHIP_NO_ERROR) {
            ESP_LOGE(TAG, "Subscribe request failed: %" CHIP_ERROR_FORMAT, err.Format());
            mClient.reset();
            mState = State::kFailed;
        }
        notify_status();
    }

    /* ReadClient::Callback */

    void OnAttributeData(const ConcreteDataAttributePath &path, TLV::TLVReader *data, const StatusIB &status) override
    {
        if (data == nullptr) {
            ESP_LOGW(TAG, "Attribute 0x%" PRIx32 "/0x%" PRIx32 " error status 0x%x", path.mClusterId, path.mAttributeId,
                     to_underlying(status.mStatus));
            if (path.mClusterId == ColorControl::Id &&
                path.mAttributeId == ColorControl::Attributes::ColorTemperatureMireds::Id) {
                switch_app_post_color_temp(false, 0);
            }
            return;
        }
        if (path.mClusterId == OnOff::Id && path.mAttributeId == OnOff::Attributes::OnOff::Id) {
            bool on;
            if (DataModel::Decode(*data, on) == CHIP_NO_ERROR) {
                ESP_LOGI(TAG, "Light ep%u OnOff=%d", path.mEndpointId, on);
                switch_app_post_onoff(on);
            }
        } else if (path.mClusterId == LevelControl::Id &&
                   path.mAttributeId == LevelControl::Attributes::CurrentLevel::Id) {
            DataModel::Nullable<uint8_t> level;
            if (DataModel::Decode(*data, level) == CHIP_NO_ERROR) {
                ESP_LOGI(TAG, "Light ep%u CurrentLevel=%d", path.mEndpointId, level.IsNull() ? -1 : level.Value());
                switch_app_post_level(!level.IsNull(), level.ValueOr(0));
            }
        } else if (path.mClusterId == ColorControl::Id) {
            uint16_t mireds;
            if (DataModel::Decode(*data, mireds) != CHIP_NO_ERROR) {
                return;
            }
            switch (path.mAttributeId) {
            case ColorControl::Attributes::ColorTemperatureMireds::Id:
                ESP_LOGI(TAG, "Light ep%u ColorTemperatureMireds=%u", path.mEndpointId, mireds);
                switch_app_post_color_temp(true, mireds);
                break;
            case ColorControl::Attributes::ColorTempPhysicalMinMireds::Id:
                ESP_LOGI(TAG, "Light ep%u ColorTempPhysicalMinMireds=%u", path.mEndpointId, mireds);
                switch_app_post_color_temp_min(mireds);
                break;
            case ColorControl::Attributes::ColorTempPhysicalMaxMireds::Id:
                ESP_LOGI(TAG, "Light ep%u ColorTempPhysicalMaxMireds=%u", path.mEndpointId, mireds);
                switch_app_post_color_temp_max(mireds);
                break;
            default:
                break;
            }
        }
    }

    void OnSubscriptionEstablished(SubscriptionId id) override
    {
        ESP_LOGI(TAG, "Subscription 0x%" PRIx32 " to 0x" ChipLogFormatX64 " established", id,
                 ChipLogValueX64(mTarget.node));
        mState = State::kSubscribed;
        notify_status();
    }

    CHIP_ERROR OnResubscriptionNeeded(ReadClient *client, CHIP_ERROR cause) override
    {
        ESP_LOGW(TAG, "Subscription to 0x" ChipLogFormatX64 " lost: %" CHIP_ERROR_FORMAT, ChipLogValueX64(mTarget.node),
                 cause.Format());
        mState = State::kResubscribing;
        notify_status();
        return ReadClient::Callback::OnResubscriptionNeeded(client, cause);
    }

    void OnError(CHIP_ERROR error) override
    {
        ESP_LOGW(TAG, "Subscription error: %" CHIP_ERROR_FORMAT, error.Format());
    }

    void OnDone(ReadClient *client) override
    {
        // Only reached when auto-resubscribe gives up; the periodic refresh retries.
        mClient.reset();
        mState = State::kFailed;
        notify_status();
    }

    Target mTarget;
    State mState = State::kIdle;
    AttributePathParams mPaths[kMaxEndpointsPerLight * kPathsPerEndpoint];
    Platform::UniquePtr<ReadClient> mClient;
    chip::Callback::Callback<OnDeviceConnected> mOnConnected;
    chip::Callback::Callback<OnDeviceConnectionFailure> mOnFailure;
};

LightSubscription g_subscriptions[kMaxLights];

size_t collect_targets(Target (&targets)[kMaxLights])
{
    size_t count = 0;
    for (const auto &entry : Binding::Table::GetInstance()) {
        if (entry.type != Binding::MATTER_UNICAST_BINDING || entry.local != g_switch_endpoint) {
            continue;
        }
        if (entry.clusterId.has_value() && *entry.clusterId != OnOff::Id && *entry.clusterId != LevelControl::Id &&
            *entry.clusterId != ColorControl::Id) {
            continue;
        }
        Target candidate;
        candidate.fabric = entry.fabricIndex;
        candidate.node = entry.nodeId;

        Target *target = nullptr;
        for (size_t i = 0; i < count; i++) {
            if (targets[i].SameNode(candidate)) {
                target = &targets[i];
            }
        }
        if (target == nullptr) {
            if (count == kMaxLights) {
                ESP_LOGW(TAG, "More than %u bound lights, ignoring the rest", (unsigned)kMaxLights);
                continue;
            }
            targets[count] = candidate;
            target = &targets[count++];
        }
        target->AddEndpoint(entry.remote);
    }
    return count;
}

void notify_status()
{
    switch_link_status_t status;
    bool any_target = false, any_subscribed = false, any_pending = false;
    for (auto &sub : g_subscriptions) {
        switch (sub.GetState()) {
        case LightSubscription::State::kIdle:
            continue;
        case LightSubscription::State::kSubscribed:
            any_subscribed = true;
            break;
        case LightSubscription::State::kConnecting:
        case LightSubscription::State::kSubscribing:
            any_pending = true;
            break;
        default:
            break;
        }
        any_target = true;
    }

    if (Server::GetInstance().GetFabricTable().FabricCount() == 0) {
        status = SWITCH_LINK_NOT_COMMISSIONED;
    } else if (!any_target) {
        status = SWITCH_LINK_NO_BINDINGS;
    } else if (any_subscribed) {
        status = SWITCH_LINK_ONLINE;
    } else if (any_pending) {
        status = SWITCH_LINK_CONNECTING;
    } else {
        status = SWITCH_LINK_OFFLINE;
    }

    if (status != g_last_status) {
        g_last_status = status;
        switch_app_post_status(status);
    }
}

void periodic_refresh(System::Layer *layer, void *)
{
    matter_glue_refresh();
    layer->StartTimer(kRefreshPeriod, periodic_refresh, nullptr);
}

/* ---------------------------------------------------------------------------
 * Commands to bound lights (LevelControl and ColorControl)
 *
 * The command parameters are packed into request_handle_t::request_data so that
 * no allocation has to outlive the asynchronous binding/CASE flow:
 *   bits 0..7 direction, 8..15 step size or rate, 16..31 transition time.
 * ------------------------------------------------------------------------- */

uint32_t pack(uint8_t dir, uint8_t amount, uint16_t transition)
{
    return dir | (uint32_t(amount) << 8) | (uint32_t(transition) << 16);
}

template <typename F>
void with_command(const client::request_handle_t *req, F &&send)
{
    const uint32_t packed = static_cast<uint32_t>(reinterpret_cast<uintptr_t>(req->request_data));
    const bool up = (packed & 0xFF) == SWITCH_DIR_UP;
    const uint8_t amount = (packed >> 8) & 0xFF;
    const uint16_t transition = static_cast<uint16_t>(packed >> 16);

    if (req->command_path.mClusterId == ColorControl::Id) {
        // "Up" on the switch means cooler, i.e. fewer mireds, which is the cluster's "down".
        // Min/max 0 = limited by the light's physical range.
        switch (req->command_path.mCommandId) {
        case ColorControl::Commands::StepColorTemperature::Id: {
            ColorControl::Commands::StepColorTemperature::Type cmd;
            cmd.stepMode = up ? ColorControl::StepModeEnum::kDown : ColorControl::StepModeEnum::kUp;
            cmd.stepSize = amount;
            cmd.transitionTime = transition;
            send(DataModel::EncodableType<decltype(cmd)>(cmd));
            break;
        }
        case ColorControl::Commands::MoveColorTemperature::Id: {
            ColorControl::Commands::MoveColorTemperature::Type cmd;
            cmd.moveMode = up ? ColorControl::MoveModeEnum::kDown : ColorControl::MoveModeEnum::kUp;
            cmd.rate = amount;
            send(DataModel::EncodableType<decltype(cmd)>(cmd));
            break;
        }
        case ColorControl::Commands::StopMoveStep::Id: {
            ColorControl::Commands::StopMoveStep::Type cmd;
            send(DataModel::EncodableType<decltype(cmd)>(cmd));
            break;
        }
        default:
            ESP_LOGW(TAG, "Unsupported ColorControl command 0x%" PRIx32, req->command_path.mCommandId);
        }
        return;
    }

    switch (req->command_path.mCommandId) {
    case LevelControl::Commands::StepWithOnOff::Id: {
        LevelControl::Commands::StepWithOnOff::Type cmd;
        cmd.stepMode = up ? LevelControl::StepModeEnum::kUp : LevelControl::StepModeEnum::kDown;
        cmd.stepSize = amount;
        cmd.transitionTime.SetNonNull(transition);
        send(DataModel::EncodableType<decltype(cmd)>(cmd));
        break;
    }
    case LevelControl::Commands::MoveWithOnOff::Id: {
        LevelControl::Commands::MoveWithOnOff::Type cmd;
        cmd.moveMode = up ? LevelControl::MoveModeEnum::kUp : LevelControl::MoveModeEnum::kDown;
        cmd.rate.SetNonNull(amount);
        send(DataModel::EncodableType<decltype(cmd)>(cmd));
        break;
    }
    case LevelControl::Commands::StopWithOnOff::Id: {
        LevelControl::Commands::StopWithOnOff::Type cmd;
        send(DataModel::EncodableType<decltype(cmd)>(cmd));
        break;
    }
    default:
        ESP_LOGW(TAG, "Unsupported LevelControl command 0x%" PRIx32, req->command_path.mCommandId);
    }
}

void on_command_success(void *, const ConcreteCommandPath &path, const StatusIB &status, TLV::TLVReader *)
{
    ESP_LOGI(TAG, "Command 0x%" PRIx32 " to ep%u: status 0x%x", path.mCommandId, path.mEndpointId,
             to_underlying(status.mStatus));
}

void on_command_failure(void *, CHIP_ERROR error)
{
    ESP_LOGW(TAG, "Command failed: %" CHIP_ERROR_FORMAT, error.Format());
}

bool is_switch_command(const client::request_handle_t *req)
{
    return req->type == client::INVOKE_CMD &&
        (req->command_path.mClusterId == LevelControl::Id || req->command_path.mClusterId == ColorControl::Id);
}

void on_unicast_request(client::peer_device_t *peer, client::request_handle_t *req, void *)
{
    if (!is_switch_command(req)) {
        return;
    }
    with_command(req, [&](const DataModel::EncodableToTLV &encodable) {
        client::interaction::invoke::send_request(nullptr, peer, req->command_path, encodable, on_command_success,
                                                  on_command_failure, NullOptional);
    });
}

void on_group_request(uint8_t fabric_index, client::request_handle_t *req, void *)
{
    if (!is_switch_command(req)) {
        return;
    }
    with_command(req, [&](const DataModel::EncodableToTLV &encodable) {
        client::interaction::invoke::send_group_request(fabric_index, req->command_path, encodable);
    });
}

void send_command(ClusterId cluster, CommandId command, uint32_t packed)
{
    client::request_handle_t req;
    req.type = client::INVOKE_CMD;
    req.command_path = {0, 0, cluster, command, CommandPathFlags::kEndpointIdValid};
    req.request_data = reinterpret_cast<void *>(static_cast<uintptr_t>(packed));

    lock::ScopedChipStackLock lock(portMAX_DELAY);
    if (client::cluster_update(g_switch_endpoint, &req) != ESP_OK) {
        ESP_LOGW(TAG, "Failed to dispatch command 0x%" PRIx32 " to bound lights", command);
    }
}

} // namespace

void matter_glue_init(uint16_t switch_endpoint_id)
{
    g_switch_endpoint = switch_endpoint_id;
    client::set_request_callback(on_unicast_request, on_group_request, nullptr);
}

void matter_glue_refresh()
{
    Target targets[kMaxLights];
    size_t count = collect_targets(targets);

    // Drop subscriptions whose binding disappeared or changed.
    for (auto &sub : g_subscriptions) {
        if (sub.GetState() == LightSubscription::State::kIdle) {
            continue;
        }
        bool wanted = false;
        for (size_t i = 0; i < count; i++) {
            wanted |= targets[i] == sub.GetTarget();
        }
        if (!wanted) {
            ESP_LOGI(TAG, "Dropping subscription to 0x" ChipLogFormatX64, ChipLogValueX64(sub.GetTarget().node));
            sub.Stop();
        }
    }

    // Start new ones and retry failed ones.
    for (size_t i = 0; i < count; i++) {
        LightSubscription *existing = nullptr, *free_slot = nullptr;
        for (auto &sub : g_subscriptions) {
            if (sub.GetState() == LightSubscription::State::kIdle) {
                free_slot = free_slot ? free_slot : &sub;
            } else if (sub.GetTarget() == targets[i]) {
                existing = &sub;
            }
        }
        if (existing) {
            existing->RetryIfFailed();
        } else if (free_slot) {
            free_slot->Start(targets[i]);
        }
    }

    notify_status();
}

void matter_glue_start_periodic()
{
    DeviceLayer::SystemLayer().StartTimer(kRefreshPeriod, periodic_refresh, nullptr);
}

/* ---- matter_* commands used by Rust (called from the Rust app thread) ---- */

extern "C" void matter_level_step(uint8_t dir, uint8_t step_size, uint16_t transition_ds)
{
    send_command(LevelControl::Id, LevelControl::Commands::StepWithOnOff::Id, pack(dir, step_size, transition_ds));
}

extern "C" void matter_level_move(uint8_t dir, uint8_t rate)
{
    send_command(LevelControl::Id, LevelControl::Commands::MoveWithOnOff::Id, pack(dir, rate, 0));
}

extern "C" void matter_level_stop(void)
{
    send_command(LevelControl::Id, LevelControl::Commands::StopWithOnOff::Id, 0);
}

extern "C" void matter_ct_step(uint8_t dir, uint8_t step_mireds, uint16_t transition_ds)
{
    send_command(ColorControl::Id, ColorControl::Commands::StepColorTemperature::Id,
                 pack(dir, step_mireds, transition_ds));
}

extern "C" void matter_ct_move(uint8_t dir, uint8_t rate_mireds_per_s)
{
    send_command(ColorControl::Id, ColorControl::Commands::MoveColorTemperature::Id, pack(dir, rate_mireds_per_s, 0));
}

extern "C" void matter_ct_stop(void)
{
    send_command(ColorControl::Id, ColorControl::Commands::StopMoveStep::Id, 0);
}

extern "C" void matter_factory_reset(void)
{
    ESP_LOGW(TAG, "Factory reset requested from buttons");
#if CHIP_DEVICE_CONFIG_ENABLE_THREAD_SRP_CLIENT
    // The ESP32 platform does not unregister from the Border Router's SRP server on
    // factory reset. The stale registration (same fabric/node name, old key) would
    // make the server reject the device's registration after re-commissioning.
    // Blocks up to 2 s waiting for the server; must not hold the CHIP lock.
    if (DeviceLayer::ThreadStackMgr().ClearAllSrpHostAndServices() != CHIP_NO_ERROR) {
        ESP_LOGW(TAG, "Failed to unregister from SRP server");
    }
#endif
    lock::ScopedChipStackLock lock(portMAX_DELAY);
    esp_matter::factory_reset();
}
